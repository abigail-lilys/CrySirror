// SPDX-License-Identifier: MPL-2.0
//! Authored historical worlds, original UnityEngine CIL and CPU mixer output.
use super::*;
use crate::native::{
    bind::{audio, props},
    session::Session,
};
use crysirror_audio::channels::ChannelAudio;
use crysirror_core::{
    service::{AudioPlaybackInfo, AudioPreparation, AudioRequest, FileSystem, HostServices},
    state::{ClientId, Command},
};
use crysirror_dotnet::clr::{Runtime, Value};
use crysirror_tasks::TaskPool;
use std::time::{Duration, Instant};

const CLIENT: ClientId = ClientId(7);
const WAVE: &str = "d22c5e92c1481c65be1584b58ed56203852c52ca99b466a3cb9e1ec513ccd0e1";
const OGG: &str = "a6c41433175bd9f4c54f07be879094920f0cd175bce6a4d40b9572ae30b86337";

struct CpuHost {
    storage: Arc<Fixture>,
    audio: ChannelAudio,
    plays: Vec<(u32, u64, u64)>,
    shots: Vec<u32>,
    seeks: Vec<(u32, u64)>,
}
fn io(e: anyhow::Error) -> Error {
    Error::Io(format!("{e:#}"))
}
impl FileSystem for CpuHost {
    fn read(&mut self, _: ClientId, p: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        self.storage.read(p)
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(Error::ReadOnly)
    }
}
impl HostServices for CpuHost {
    fn now_ms(&self) -> u64 {
        0
    }
    fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> {
        Ok(())
    }
    fn begin_audio(&mut self, c: ClientId, req: AudioRequest) -> crysirror_core::Result<u64> {
        let AudioRequest::Play {
            channel,
            source,
            intro: None,
            parameters,
        } = &req
        else {
            return Err(Error::Invalid("expected encoded original Unity 3.x clip"));
        };
        let sha: String = crysirror_resource::checksum::sha256(&source.bytes)
            .iter()
            .map(|x| format!("{x:02x}"))
            .collect();
        let frames = match source.bytes.len() {
            1_453_708 => {
                assert_eq!(sha, WAVE);
                assert_eq!(&source.bytes[..4], b"RIFF");
                726_832
            }
            7_452 => {
                assert_eq!(sha, OGG);
                assert_eq!(&source.bytes[..4], b"OggS");
                22_050
            }
            40_044 => {
                assert_eq!(&source.bytes[..4], b"RIFF");
                20_000
            }
            n => panic!("unexpected media length {n}"),
        };
        assert_eq!(source.frame_limit, Some(frames));
        if let Some(frame) = parameters.start_frame {
            self.plays.push((*channel, frame, frames));
        } else {
            assert!(matches!(frames, 20_000 | 22_050));
            self.shots.push(*channel);
        }
        self.audio
            .begin_preparation(c.0, req, self.storage.clone())
            .map_err(io)
    }
    fn audio_preparation(
        &mut self,
        c: ClientId,
        ticket: u64,
    ) -> crysirror_core::Result<AudioPreparation> {
        self.audio.preparation(c.0, ticket).map_err(io)
    }
    fn release_audio(&mut self, c: ClientId, ticket: u64) -> crysirror_core::Result<()> {
        self.audio.release_preparation(c.0, ticket).map_err(io)
    }
    fn audio_playing(&self, c: ClientId, channel: u32) -> crysirror_core::Result<bool> {
        Ok(self.audio.is_playing(c.0, channel))
    }
    fn audio_info(
        &self,
        c: ClientId,
        channel: u32,
    ) -> crysirror_core::Result<Option<AudioPlaybackInfo>> {
        self.audio.playback_info(c.0, channel).map_err(io)
    }
    fn begin_audio_seek(
        &mut self,
        c: ClientId,
        channel: u32,
        frame: u64,
    ) -> crysirror_core::Result<u64> {
        let ticket = self
            .audio
            .begin_channel_seek(c.0, channel, frame)
            .map_err(io)?;
        self.seeks.push((channel, frame));
        Ok(ticket)
    }
    fn audio_seek_preparation(
        &mut self,
        c: ClientId,
        ticket: u64,
    ) -> crysirror_core::Result<AudioPreparation> {
        self.audio.channel_seek_preparation(c.0, ticket).map_err(io)
    }
    fn release_audio_seek(&mut self, c: ClientId, ticket: u64) -> crysirror_core::Result<()> {
        self.audio.release_channel_seek(c.0, ticket).map_err(io)
    }
    fn submit_audio(&mut self, c: ClientId, req: AudioRequest) -> crysirror_core::Result<()> {
        self.audio.submit(c.0, req).map_err(io)
    }
}
impl CpuHost {
    fn info(&self, channel: u32) -> Result<AudioPlaybackInfo> {
        self.audio
            .playback_info(CLIENT.0, channel)?
            .context("primary mixer voice")
    }
    fn pcm(&mut self) -> Result<Vec<[f32; 2]>> {
        self.audio.render(16)?;
        let block = self.audio.take_output();
        assert_eq!(block.len(), 768);
        Ok(block)
    }
}
fn peak(samples: &[[f32; 2]], ch: usize) -> f32 {
    samples.iter().map(|x| x[ch].abs()).fold(0., f32::max)
}

#[test]
#[ignore = "UNITY_3_FORMAT8_BOOT: authored exact Win32 reference clip cursor fixture"]
fn original_compact3_audio_pan_binding_runs_through_awake() -> Result<()> {
    let (root, config) = fixture()?;
    let storage = Fixture::storage(&root);
    let mut live = Live::start(prepare(config, storage, Cancellation::default())?, 0)?;
    let s = live
        .session
        .as_mut()
        .context("audio binding fixture session")?;
    let mut vm = live.domain.lock()?;
    let script = vm
        .assemblies()
        .find(|(_, a)| a.name == "FixtureRoot")
        .map(|(id, _)| id)
        .context("script assembly")?;
    let marker = vm
        .invoke_static(script, "HistoricalFixture.First", "Read", &[])?
        .context("marker")?;
    assert_eq!(
        crate::native::text(&vm, &marker)?,
        "AE",
        "{:?}",
        s.take_log()
    );
    eprintln!(
        "{}: exact guest Prime call reached Awake/E markers",
        s.engine.unity_version
    );
    Ok(())
}

#[test]
#[ignore = "UNITY_3_FORMAT8_BOOT: exact Win32 fixture and verified WAV/Ogg cache payloads"]
fn original_compact3_audio_cursor_controls_real_pcm() -> Result<()> {
    let (root, config) = fixture()?;
    let storage = Fixture::storage(&root);
    let mut live = Live::start(
        prepare(config, storage.clone(), Cancellation::default())?,
        0,
    )?;
    let s = live
        .session
        .as_mut()
        .context("original 3.x audio session")?;
    let mut vm = live.domain.lock()?;
    let script = vm
        .assemblies()
        .find(|(_, a)| a.name == "FixtureRoot")
        .map(|(id, _)| id)
        .context("script assembly")?;
    let read = |vm: &mut Runtime| -> Result<String> {
        let marker = vm
            .invoke_static(script, "HistoricalFixture.First", "Read", &[])?
            .context("marker")?;
        Ok(crate::native::text(vm, &marker)?)
    };
    let step = |vm: &mut Runtime, phase| -> Result<()> {
        assert_eq!(
            vm.invoke_static(
                script,
                "HistoricalFixture.First",
                "Step",
                &[Value::I32(phase)]
            )?,
            None
        );
        Ok(())
    };
    let cursor = |vm: &mut Runtime, frame: u64, rate: u64| -> Result<()> {
        assert_eq!(
            vm.invoke_static(script, "HistoricalFixture.First", "Samples", &[])?,
            Some(Value::I32(frame as i32))
        );
        assert_eq!(
            vm.invoke_static(script, "HistoricalFixture.First", "Seconds", &[])?,
            Some(Value::F32((frame * 1000 / rate) as f32 / 1000.))
        );
        Ok(())
    };
    let curves = |s: &Session, source| -> Result<()> {
        let (f, _) = props::component_fields(&s.engine, source)?;
        let curve = f
            .fields("panLevelCustomCurve")
            .context("replaced panLevel curve")?;
        let [crate::managed::Value::Struct(key)] = curve.array("m_Curve").context("curve keys")?
        else {
            anyhow::bail!("one exact replacement key");
        };
        for name in ["time", "value", "inSlope", "outSlope"] {
            assert_eq!(key.float(name), Some(0.));
        }
        assert_eq!(curve.int("m_PreInfinity"), Some(2));
        assert_eq!(curve.int("m_PostInfinity"), Some(2));
        assert_eq!(f.float("Pan2D"), Some(-1.));
        let wrapper = s.engine.world()?.wrapper(source)?;
        assert_eq!(s.engine.world()?.id(&wrapper)?, source);
        Ok(())
    };
    assert_eq!(read(&mut vm)?, "AE", "{:?}", s.take_log());
    s.update(&mut vm, 16)?;
    assert_eq!(read(&mut vm)?, "AESU");
    let source = {
        let w = s.engine.world()?;
        let &[source] = w.component_ids(audio::CLASS_AUDIO_SOURCE) else {
            anyhow::bail!("one AudioSource");
        };
        source
    };
    let mut host = CpuHost {
        storage: storage.clone(),
        audio: ChannelAudio::default(),
        plays: vec![],
        shots: vec![],
        seeks: vec![],
    };
    let pool = TaskPool::new("unity-3x-cursor-encoded", 2, 4)?;
    // No elapsed application wall time or output hardware is used.
    // Repeated sync with unchanged app time publishes worker results; the
    // CPU mixer below alone advances playback. Exposes wall-clock guesses.
    let sync = |s: &mut Session, host: &mut CpuHost| s.sound.sync(&s.engine, host, CLIENT, &pool);
    let wait = |s: &mut Session, host: &mut CpuHost, channel| -> Result<AudioPlaybackInfo> {
        let end = Instant::now() + Duration::from_secs(3);
        while host.audio_info(CLIENT, channel)?.is_none() {
            sync(s, host)?;
            assert!(Instant::now() < end, "audio worker did not publish");
            std::thread::sleep(Duration::from_millis(1));
        }
        sync(s, host)?;
        host.info(channel)
    };

    step(&mut vm, 0)?;
    curves(s, source)?;
    let first = wait(s, &mut host, 1)?;
    assert_eq!(first.position_frames, 10037);
    assert_eq!(host.plays, [(1, 10037, 726_832)]);
    cursor(&mut vm, 10037, 48000)?;
    let block = host.pcm()?;
    assert!(peak(&block, 0) > 1e-4 && peak(&block, 1) < 1e-7);
    let frozen = host.info(1)?.position_frames;
    assert_eq!(frozen, 10037 + 768);
    sync(s, &mut host)?;
    cursor(&mut vm, frozen, 48000)?;
    step(&mut vm, 1)?;
    sync(s, &mut host)?;
    assert!(host.info(1)?.paused);
    for _ in 0..2 {
        assert!(host.pcm()?.iter().all(|f| *f == [0.; 2]));
        assert_eq!(host.info(1)?.position_frames, frozen);
    }
    step(&mut vm, 2)?;
    sync(s, &mut host)?;
    assert!(!host.info(1)?.paused);
    assert_eq!(host.info(1)?.position_frames, frozen);
    assert_eq!(host.plays.len(), 1, "resume kept the sole live voice");
    assert!(peak(&host.pcm()?, 0) > 1e-4);
    let muted_start = host.info(1)?.position_frames;
    step(&mut vm, 3)?;
    sync(s, &mut host)?;
    assert!(host.pcm()?.iter().all(|f| *f == [0.; 2]));
    let pitched_start = host.info(1)?.position_frames;
    assert_eq!(pitched_start, muted_start + 768);
    step(&mut vm, 4)?;
    sync(s, &mut host)?;
    let block = host.pcm()?;
    assert!(peak(&block, 0) < 1e-7 && peak(&block, 1) > 1e-4);
    assert_eq!(
        host.plays.len(),
        1,
        "same clip and positive pitch do not allocate"
    );
    let pitched_end = host.info(1)?.position_frames;
    assert!(
        pitched_end.abs_diff(pitched_start + 1536) <= 1,
        "2x rate: {pitched_start}--{pitched_end}"
    );

    // Pause and source identity must survive a seek. The submitted frames
    // are inspected independently from the CIL AudioSource getter.
    step(&mut vm, 1)?;
    sync(s, &mut host)?;
    let wait_seek = |s: &mut Session, host: &mut CpuHost, target| -> Result<AudioPlaybackInfo> {
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            sync(s, host)?;
            let info = host.info(1)?;
            if info.position_frames == target {
                return Ok(info);
            }
            assert!(
                Instant::now() < end,
                "same primary did not seek to {target}"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    step(&mut vm, 5)?;
    assert!(wait_seek(s, &mut host, 6576)?.paused);
    step(&mut vm, 6)?;
    assert!(wait_seek(s, &mut host, 13021)?.paused);
    assert_eq!(host.plays, [(1, 10037, 726_832)]);
    assert_eq!(host.seeks, [(1, 6576), (1, 13021)]);
    cursor(&mut vm, 13021, 48000)?;
    step(&mut vm, 7)?;
    assert_eq!(wait(s, &mut host, 2)?.position_frames, 22011);
    assert!(!host.audio.is_playing(CLIENT.0, 1));
    assert_eq!(host.plays[1], (2, 22011, 22_050));
    let block = host.pcm()?;
    assert!(
        block.iter().any(|f| (f[0] - f[1]).abs() > 1e-4),
        "actual stereo Ogg"
    );
    let rolled = host.info(2)?;
    assert!(rolled.looping && rolled.first_pass_complete);
    assert!((600..750).contains(&rolled.position_frames));
    sync(s, &mut host)?;
    cursor(&mut vm, rolled.position_frames, 44100)?;
    step(&mut vm, 8)?;
    sync(s, &mut host)?;
    assert!(!host.audio.is_playing(CLIENT.0, 2));
    assert_eq!(wait(s, &mut host, 3)?.position_frames, 22011);
    assert_eq!(host.plays[2], (3, 22011, 22_050));
    assert_eq!(host.plays.len(), 3);

    s.update(&mut vm, 32)?;
    sync(s, &mut host)?;
    assert!(
        !host.audio.is_playing(CLIENT.0, 3),
        "scene unload retires live primary"
    );
    assert!(!s.engine.world()?.objects.contains_key(&source));
    assert_eq!(read(&mut vm)?, "AESUDXBFTW");
    assert_eq!(s.finish_quit(&mut vm)?, Some(0));
    let quit_trace = read(&mut vm)?;
    assert_eq!(quit_trace, "AESUDXBFTWQdx");
    assert!(s.engine.world()?.scenes.is_empty());
    let version = s.engine.unity_version.clone();
    let original_dll = fs::read(root.join("Fixture_Data/Managed/UnityEngine.dll"))?;
    let mut wrong = Runtime::with_game_config(Default::default());
    wrong.load_assembly(&original_dll)?;
    let other = if version == "3.0.0f5" {
        "3.1.0f4"
    } else {
        "3.0.0f5"
    };
    let wrong_engine = crate::native::session::empty_engine(other, [320, 240]);
    crate::native::bind::install(&mut wrong, &wrong_engine);
    for (method, arity) in [
        ("get_pan", 0),
        ("set_pan", 1),
        ("get_panLevel", 0),
        ("set_panLevel", 1),
    ] {
        assert!(!wrong.has_named_binding("UnityEngine.AudioSource", method, arity, false));
    }
    drop(vm);
    drop(live);
    let saved: Vec<_> = storage.saves.lock().unwrap().values().cloned().collect();
    assert_eq!(saved.len(), 1);
    assert!(saved[0].starts_with(b"CSUPREF1"));
    assert!(
        saved[0].ends_with(
            &quit_trace
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>()
        )
    );

    eprintln!(
        "{version}: publisher WAV/OGG, PCM exact start/seek; paused {frozen}, mute advances, 2x rate, stereo loop wrapped to {}, scene release and quit",
        rolled.position_frames
    );
    Ok(())
}

#[test]
#[ignore = "UNITY_3_FORMAT8_BOOT: original Win32 3.x voice-query fixture with publisher Ogg"]
fn original_compact3_primary_voice_query_not_shot_or_wallclock() -> Result<()> {
    let (root, config) = fixture()?;
    let storage = Fixture::storage(&root);
    let mut live = Live::start(
        prepare(config, storage.clone(), Cancellation::default())?,
        0,
    )?;
    let s = live.session.as_mut().context("legacy audio native world")?;
    let mut vm = live.domain.lock()?;
    let script = vm
        .assemblies()
        .find(|(_, a)| a.name == "FixtureRoot")
        .map(|(id, _)| id)
        .context("script assembly")?;
    let running = |vm: &mut Runtime, expected: bool| -> Result<()> {
        let v = vm.invoke_static(script, "HistoricalFixture.First", "Playing", &[])?;
        assert_eq!(v, Some(Value::I32(i32::from(expected))));
        Ok(())
    };
    let step = |vm: &mut Runtime, phase| -> Result<()> {
        assert_eq!(
            vm.invoke_static(
                script,
                "HistoricalFixture.First",
                "Step",
                &[Value::I32(phase)]
            )?,
            None
        );
        Ok(())
    };

    s.update(&mut vm, 16)?;
    let fixed_clock = s.engine.clock()?.realtime;
    let mut host = CpuHost {
        storage: storage.clone(),
        audio: ChannelAudio::default(),
        plays: vec![],
        shots: vec![],
        seeks: vec![],
    };
    let pool = TaskPool::new("unity-3x-primary-voice", 2, 4)?;
    let sync = |s: &mut Session, host: &mut CpuHost| s.sound.sync(&s.engine, host, CLIENT, &pool);
    let wait = |s: &mut Session, host: &mut CpuHost, channel| -> Result<AudioPlaybackInfo> {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            sync(s, host)?;
            if let Some(p) = host.audio_info(CLIENT, channel)? {
                sync(s, host)?;
                return Ok(p);
            }
            assert!(Instant::now() < until, "voice {channel} did not publish");
            std::thread::sleep(Duration::from_millis(1));
        }
    };

    running(&mut vm, false)?;
    step(&mut vm, 0)?;
    running(&mut vm, false)?;
    assert!(wait(s, &mut host, 1)?.source_playing);
    assert_eq!(host.shots, [1]);
    let mut original_shot_peak = 0f32;
    for _ in 0..4 {
        let block = host.pcm()?;
        original_shot_peak = original_shot_peak.max(peak(&block, 0)).max(peak(&block, 1));
        sync(s, &mut host)?;
        running(&mut vm, false)?;
    }
    assert!(
        original_shot_peak > 1e-4,
        "one-shot really plays the publisher Ogg"
    );

    step(&mut vm, 1)?;
    running(&mut vm, true)?;
    let p = wait(s, &mut host, 2)?;
    assert_eq!(p.position_frames, 22011);
    assert_eq!(host.plays, [(2, 22011, 22_050)]);
    assert!(
        host.info(1)?.source_playing,
        "one-shot remains separately allocated"
    );
    step(&mut vm, 2)?;
    sync(s, &mut host)?;
    running(&mut vm, false)?;
    assert!(host.info(1)?.paused && host.info(2)?.paused);
    assert!(host.pcm()?.iter().all(|x| *x == [0.; 2]));
    assert_eq!(host.info(2)?.position_frames, 22011);
    step(&mut vm, 3)?;
    sync(s, &mut host)?;
    running(&mut vm, true)?;
    assert!(!host.info(1)?.paused && !host.info(2)?.paused);
    assert_eq!(host.plays.len(), 1);
    host.pcm()?;
    sync(s, &mut host)?;
    assert!(host.info(1)?.source_playing);
    assert!(
        host.audio_info(CLIENT, 2)?
            .is_none_or(|x| !x.source_playing)
    );
    running(&mut vm, false)?;

    // Repeat EOF with the one-shot explicitly gone, proving no dependency
    // on either its registry or the untouched application clock.
    step(&mut vm, 4)?;
    sync(s, &mut host)?;
    assert!(!host.audio.is_playing(CLIENT.0, 1));
    step(&mut vm, 1)?;
    assert_eq!(wait(s, &mut host, 3)?.position_frames, 22011);
    running(&mut vm, true)?;
    host.pcm()?;
    sync(s, &mut host)?;
    assert!(
        host.audio_info(CLIENT, 3)?
            .is_none_or(|x| !x.source_playing)
    );
    assert_eq!(s.engine.clock()?.realtime, fixed_clock);
    running(&mut vm, false)?;

    // A Pause issued after natural EOF may not resurrect the stale
    // channel. Play takes the original new-primary path with the preset.
    step(&mut vm, 2)?;
    running(&mut vm, false)?;
    step(&mut vm, 3)?;
    let fresh = wait(s, &mut host, 4)?;
    assert_eq!(fresh.position_frames, 22011);
    assert!(fresh.source_playing && !fresh.paused);
    running(&mut vm, true)?;
    assert_eq!(
        host.plays,
        [(2, 22011, 22_050), (3, 22011, 22_050), (4, 22011, 22_050)]
    );
    step(&mut vm, 5)?;
    sync(s, &mut host)?;
    running(&mut vm, false)?;
    assert!(
        host.plays
            .iter()
            .all(|&(id, _, _)| !host.audio.is_playing(CLIENT.0, id))
    );
    s.update(&mut vm, 32)?;
    assert_eq!(s.finish_quit(&mut vm)?, Some(0));
    assert!(s.engine.world()?.scenes.is_empty());
    let ver = s.engine.unity_version.clone();
    let mark = vm
        .invoke_static(script, "HistoricalFixture.First", "Read", &[])?
        .context("quit trace")?;
    assert_eq!(crate::native::text(&vm, &mark)?, "AESUDXBFTWQdx");
    drop(vm);
    drop(live);
    assert_eq!(storage.saves.lock().unwrap().len(), 1);
    eprintln!(
        "{ver}: audible Ogg shot with no primary, independent EOF at fixed app time, same-voice Pause/Play, fresh voice after EOF, quit 0"
    );
    Ok(())
}

#[test]
#[ignore = "UNITY_LEGACY_WIN64_CURSOR_BOOT: authored historical Win64 PCM fixture"]
fn original_win64_audio_cursor_uses_live_channel_and_cached_preset() -> Result<()> {
    verify_cursor_profile("UNITY_LEGACY_WIN64_CURSOR_BOOT", true)
}

#[test]
#[ignore = "set UNITY_32_33_BOOT to a 3.2 or 3.3 Win32 fixture with --audio-cursors"]
fn original_32_or_33_audio_cursor_controls_real_pcm() -> Result<()> {
    verify_cursor_profile("UNITY_32_33_BOOT", false)
}

fn verify_cursor_profile(key: &'static str, win64: bool) -> Result<()> {
    let root = PathBuf::from(env::var_os(key).context(key)?);
    let storage = Fixture::storage(&root);
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    let mut live = Live::start(prepare(config, storage.clone(), Cancellation::default())?, 0)?;
    let s = live.session.as_mut().context("historical audio session")?;
    let mut vm = live.domain.lock()?;
    let version = s.engine.unity_version.clone();
    let dsp_transport = matches!(version.as_str(), UNITY_42 | UNITY_43 | UNITY_45 | UNITY_46 | UNITY_47);
    assert!(if win64 { win64_release(&version) } else { matches!(version.as_str(), UNITY_32 | UNITY_33) });
    let module = crate::player::legacy3::original_main_data_engine(&vm, &version)
        .context("original historical player module")?;
    let source = {
        let w = s.engine.world()?;
        let &[id] = w.component_ids(audio::CLASS_AUDIO_SOURCE) else {
            anyhow::bail!("one historical AudioSource");
        };
        if dsp_transport {
            let crate::native::world::Kind::Component(c) = &w.obj(id)?.kind else {
                anyhow::bail!("historical AudioSource component");
            };
            assert_eq!(c.fields.bool("BypassListenerEffects"), Some(true));
            assert_eq!(c.fields.bool("BypassReverbZones"), Some(false));
        }
        w.wrapper(id)?
    };
    let mut call = |name: &str, rest: &[Value]| -> Result<Option<Value>> {
        let method = vm.find_method(module, "UnityEngine.AudioSource", name, rest.len())?;
        let mut args = vec![source.clone()];
        args.extend_from_slice(rest);
        Ok(vm.invoke(method, &args)?)
    };
    let clip = call("get_clip", &[])?.context("Win64 audio fixture clip")?;
    assert_eq!(call("get_panLevel", &[])?, Some(Value::F32(0.25)));
    call("set_panLevel", &[Value::F32(-3.)])?;
    call("set_pan", &[Value::F32(-4.)])?;
    assert_eq!(call("get_pan", &[])?, Some(Value::F32(-1.)));
    assert_eq!(call("get_panLevel", &[])?, Some(Value::F32(0.)));
    call("set_timeSamples", &[Value::I32(10037)])?;
    assert_eq!(call("get_timeSamples", &[])?, Some(Value::I32(10037)));
    assert_eq!(call("get_time", &[])?, Some(Value::F32(10037. / 48000.)));
    call("PlayOneShot", &[clip.clone(), Value::F32(0.5)])?;
    assert_eq!(call("get_isPlaying", &[])?, Some(Value::I32(0)));

    let mut host = CpuHost {
        storage,
        audio: ChannelAudio::default(),
        plays: vec![],
        shots: vec![],
        seeks: vec![],
    };
    let pool = TaskPool::new("unity-win64-cursor", 2, 4)?;
    let sync = |s: &mut Session, host: &mut CpuHost| s.sound.sync(&s.engine, host, CLIENT, &pool);
    let wait = |s: &mut Session, host: &mut CpuHost, channel, frame| -> Result<AudioPlaybackInfo> {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            sync(s, host)?;
            if let Some(info) = host.audio_info(CLIENT, channel)?
                && info.position_frames == frame
            {
                sync(s, host)?;
                return Ok(info);
            }
            assert!(Instant::now() < until, "channel {channel} did not reach {frame}");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    assert!(wait(s, &mut host, 1, 0)?.source_playing);
    assert_eq!(call("get_isPlaying", &[])?, Some(Value::I32(0)));
    let block = host.pcm()?;
    assert!(peak(&block, 0) > 0.04 && peak(&block, 1) < 1e-7);
    call("Stop", &[])?;
    sync(s, &mut host)?;
    assert!(!host.audio.is_playing(CLIENT.0, 1));

    call("Play", &[])?;
    assert!(wait(s, &mut host, 2, 10037)?.source_playing);
    assert_eq!(call("get_time", &[])?, Some(Value::F32(0.209)));
    assert_eq!(call("get_isPlaying", &[])?, Some(Value::I32(1)));
    assert_eq!(host.plays, [(2, 10037, 20_000)]);
    assert_eq!(host.shots, [1]);

    call("Pause", &[])?;
    sync(s, &mut host)?;
    assert!(host.info(2)?.paused);
    assert_eq!(call("get_isPlaying", &[])?, Some(Value::I32(0)));
    call("set_time", &[Value::F32(0.137)])?;
    let (frames, seconds) = if win64 { (6576, 0.137) } else { (6528, 0.136) };
    assert!(wait(s, &mut host, 2, frames)?.paused);
    assert_eq!(call("get_time", &[])?, Some(Value::F32(seconds)));
    call("set_timeSamples", &[Value::I32(13021)])?;
    assert!(wait(s, &mut host, 2, 13021)?.paused);
    assert_eq!(host.seeks, [(2, frames), (2, 13021)]);
    assert_eq!(host.plays.len(), 1);

    call("Play", &[])?;
    sync(s, &mut host)?;
    assert!(!host.info(2)?.paused);
    assert_eq!(host.info(2)?.position_frames, 13021);
    let block = host.pcm()?;
    assert!(peak(&block, 0) > 0.04 && peak(&block, 1) < 1e-7);
    sync(s, &mut host)?;
    assert_eq!(call("get_timeSamples", &[])?, Some(Value::I32(13789)));
    call("set_clip", &[clip])?;
    sync(s, &mut host)?;
    assert!(host.info(2)?.source_playing);
    call("Stop", &[])?;
    sync(s, &mut host)?;
    assert!(!host.audio.is_playing(CLIENT.0, 2));
    assert_eq!(call("get_isPlaying", &[])?, Some(Value::I32(0)));
    let preset = if dsp_transport { 13021 } else { 10037 };
    assert_eq!(call("get_timeSamples", &[])?, Some(Value::I32(preset)));
    call("Play", &[])?;
    assert!(wait(s, &mut host, 3, preset as u64)?.source_playing);
    assert_eq!(s.engine.clock()?.realtime, 0.);
    eprintln!("{version}: original public audio methods, in-place seeks, and cached PCM preset {preset}");
    Ok(())
}
