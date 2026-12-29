// SPDX-License-Identifier: MPL-2.0
//! 2019.4 AudioClip sample providers and AudioSource provider playback
//! (A81A60, A82F10, A83060).
//!
//! - A clip provider decodes frames `[start, end)` of a loaded persistent
//!   clip (end 0: the clip end) into its provider queue, wrapping with
//!   `loop`. Without `allowDrop` the decoder waits for free space (fills
//!   what is free each frame); with it, it keeps real time and frames that
//!   do not fit are dropped (the overflow event fires).
//! - Mono clips feed one channel; other clips feed the decoder's stereo.
//! - A provider registered with an AudioSource plays through that source
//!   (its volume, pan and mute) as one streamed voice consuming the queue
//!   in real time; see `output::Output::sync`.
use super::{output, provider};
use crate::native::{Engine, R, Shared, host};
use crysirror_dotnet::clr::{Runtime, Value};

pub(crate) struct Feeder {
    decoder: Box<dyn crysirror_audio::decoder::AudioSource>,
    start: u64,
    end: u64,
    looping: bool,
    drop: bool,
    position: u64,
    mono: bool,
    last: Option<f64>,
    done: bool,
}

fn argument(message: String) -> crysirror_dotnet::clr::Error {
    crysirror_dotnet::clr::Error::Managed { type_name: "System.ArgumentException".into(), message, stack_trace: Vec::new() }
}
fn invalid_operation(message: &str) -> crysirror_dotnet::clr::Error {
    crysirror_dotnet::clr::Error::Managed { type_name: "System.InvalidOperationException".into(), message: message.into(), stack_trace: Vec::new() }
}

/// Decode due frames into every clip provider's queue.
pub(crate) fn feed_all(e: &Engine, vm: &mut Runtime) -> R<()> {
    let ids: Vec<i32> = e.audio()?.clip_feeders.keys().copied().collect();
    let now = e.clock()?.realtime;
    for id in ids {
        let Some(free) = provider::free_frames(e, id)? else {
            e.audio()?.clip_feeders.remove(&id);
            continue;
        };
        let samples = {
            let mut audio = e.audio()?;
            let Some(f) = audio.clip_feeders.get_mut(&id) else { continue };
            if f.done {
                continue;
            }
            let rate = f.decoder.sample_rate() as f64;
            let want = if f.drop {
                let elapsed = f.last.map_or(free as f64 / rate, |t| (now - t).max(0.));
                (elapsed * rate) as usize
            } else {
                free
            };
            f.last = Some(now);
            let mut frames = vec![[0.0f32; 2]; want];
            let mut got = 0;
            while got < want {
                let room = ((f.end - f.position) as usize).min(want - got);
                let n = if room == 0 { 0 } else { f.decoder.read(&mut frames[got..got + room]).map_err(|err| host(err.to_string()))? };
                got += n;
                f.position += n as u64;
                if n == 0 || f.position >= f.end {
                    // An empty loop or a stream that cannot decode even
                    // one frame after seeking must not spin the player.
                    if !f.looping || (n == 0 && f.position == f.start) {
                        f.done = true;
                        break;
                    }
                    f.decoder.seek(f.start).map_err(|err| host(err.to_string()))?;
                    f.position = f.start;
                }
            }
            frames.truncate(got);
            if f.mono { frames.iter().map(|x| x[0]).collect::<Vec<_>>() } else { frames.into_iter().flatten().collect() }
        };
        if !samples.is_empty() {
            provider::feed(e, vm, id, &samples)?;
        }
    }
    Ok(())
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2018, 1) {
        return;
    }
    // 2019.1 player 43B4A0 → 42AA90 uses the same five parameters
    // on the extension class itself, before the split into an Internal owner.
    let clip_owner = if super::super::dsp::legacy::matches(vm, e) {
        "UnityEngine.Experimental.Audio.AudioClipExtensions"
    } else {
        "UnityEngine.Experimental.Audio.AudioClipExtensionsInternal"
    };
    let arity = if e.since(2020, 1) { 6 } else { 5 };
    super::on(vm, e, clip_owner, &["Internal_CreateAudioClipSampleProvider"], arity, true, |e, _, a| {
        let clip = e.world()?.id(&a[0])?;
        let (start, end, looping, drop) = (a[1].as_i64()? as u64, a[2].as_i64()?, a[3].as_i32()? != 0, a[4].as_i32()? != 0);
        // Runtime-created clips and imported DecompressOnLoad clips both
        // have resident PCM. Persistence follows the asset, not the PCM cache.
        if !matches!(&e.world()?.obj(clip)?.kind,
            crate::native::world::Kind::Asset(asset) if asset.source.is_some()) {
            return Err(argument("AudioClip.GetAudioSampleProviderId can only be used with AudioClips that represent persistent assets.".into()));
        }
        let state = super::loading::state(e, clip)?;
        if state != 2 {
            let name = e.world()?.objects.get(&clip).map(|o| o.name.clone()).unwrap_or_default();
            return Err(argument(format!("AudioClip.GetAudioSampleProviderId needs a loaded AudioClip. Clip: {name}, Current state: {state}")));
        }
        let mut decoder = output::clip_decoder(e, clip).map_err(|err| host(err.to_string()))?;
        let total = decoder.frame_count().unwrap_or(u64::MAX);
        // 2022.3.62f3 Linux player 113f475: negative offsets count
        // back from the clip's end, saturating at frame zero.
        let end = if end < 0 && a.len() == 6 {
            total.saturating_sub(end.unsigned_abs())
        } else if end <= 0 {
            total
        } else {
            (end as u64).min(total)
        };
        let position = start.min(end);
        decoder.seek(position).map_err(|err| host(err.to_string()))?;
        // On completion +c8 selects frame zero instead of the initial
        // offset (+90). 2020.3/21.3/22.3: 121ca7a, 111a26a, 1137f4a.
        let start = if a.len() == 6 && a[5].as_i32()? != 0 { 0 } else { position };
        let resident = e.audio()?.runtime_clips.get(&clip).map(|c| c.channels);
        let channels = match resident {
            Some(n) => n as usize,
            None => super::super::props::get_num(e, clip, "m_Channels", 2.0)? as usize,
        };
        let mono = channels == 1;
        let id = provider::create(e, if mono { 1 } else { 2 }, decoder.sample_rate())?;
        e.audio()?.clip_feeders.insert(id, Feeder { decoder, start, end, looping, drop, position, mono, last: None, done: false });
        Ok(Some(Value::I32(id)))
    });
    const SOURCE: &str = "UnityEngine.Experimental.Audio.AudioSourceExtensionsInternal";
    super::on(vm, e, SOURCE, &["Internal_RegisterSampleProviderWithAudioSource"], 2, true, |e, _, a| {
        let source = e.world()?.id(&a[0])?;
        let id = a[1].as_i32()?;
        if provider::format(e, id)?.is_none() {
            return Err(argument("Invalid provider.".into()));
        }
        let mut audio = e.audio()?;
        if audio.provider_sources.contains_key(&id) {
            return Err(argument("Provider already registered with another source.".into()));
        }
        audio.provider_sources.insert(id, Some(source));
        Ok(None)
    });
    super::on(vm, e, SOURCE, &["Internal_UnregisterSampleProviderFromAudioSource"], 2, true, |e, _, a| {
        e.world()?.id(&a[0])?;
        let id = a[1].as_i32()?;
        if provider::format(e, id)?.is_none() {
            return Err(argument("Invalid provider.".into()));
        }
        let mut audio = e.audio()?;
        if !matches!(audio.provider_sources.get(&id), Some(Some(_))) {
            return Err(invalid_operation("Provider not registered with source."));
        }
        audio.provider_sources.remove(&id);
        Ok(None)
    });
}

#[test]
#[ignore = "Windows Mono 2019.1.15f1 AudioModule"]
fn original_2019_1_imported_provider() -> anyhow::Result<()> {
    use crate::native::{session, bind, world};
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["SharedInternalsModule", "CoreModule", "AudioModule"] {
        vm.load_assembly(&std::fs::read(dir.join(format!("UnityEngine.{name}.dll")))?)?;
    }
    let e = session::empty_engine_for_target("2019.1.15f1", [320, 180], Some(19));
    bind::install(&mut vm, &e);
    let ty = e.managed_type(&vm, "UnityEngine.AudioClip")?;
    let obj = vm.new_object(&ty)?;
    let id = {
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        w.insert(&mut vm, id, obj, super::CLASS_AUDIO_CLIP, ty.clone(), "Imported".into(),
            world::Kind::Asset(world::Asset {
                source: Some(crate::native::assets::Source { file: 0, path_id: 7 }),
                fields: None,
            }))?;
        id
    };
    let provider = "UnityEngine.Experimental.Audio.AudioSampleProvider";
    let open = |vm: &mut Runtime, start, end, looping| {
        vm.invoke_static(ty.assembly, "UnityEngine.Experimental.Audio.AudioClipExtensions",
            "CreateAudioSampleProvider", &[Value::Object(obj), Value::I64(start), Value::I64(end),
                Value::I32(looping), Value::I32(0)])
    };
    let err = open(&mut vm, 0, 0, 0).unwrap_err().to_string();
    assert!(err.contains("Imported, Current state: 0"), "{err}");
    // Same states as loading::finish for an imported DecompressOnLoad clip.
    {
        let mut audio = e.audio()?;
        audio.imported.insert(id, super::loading::State::Ready(None));
        audio.runtime_clips.insert(id, super::clip::Resident {
            frames: 4, channels: 1, rate: 24000,
            samples: std::sync::Arc::new(vec![0.25, -0.5, 0.75, -1.0]),
        });
    }
    for (start, end, looping, want) in [
        (1, 3, 0, vec![-0.5, 0.75]),
        (2, 0, 0, vec![0.75, -1.0]),
        (1, 3, 1, vec![-0.5, 0.75, -0.5, 0.75, -0.5]),
        (2, 2, 1, vec![]),
    ] {
        let wrapper = open(&mut vm, start, end, looping)?.unwrap();
        let mut get = |name| -> anyhow::Result<i32> {
            let m = vm.find_method(ty.assembly, provider, name, 0)?;
            Ok(vm.invoke(m, std::slice::from_ref(&wrapper))?.unwrap().as_i32()?)
        };
        let p = get("get_id")?;
        assert_eq!(get("get_channelCount")?, 1);
        assert_eq!(get("get_sampleRate")?, 24000);
        feed_all(&e, &mut vm)?;
        assert_eq!(provider::take_samples(&e, p, 5)?.unwrap(), want);
        let dispose = vm.find_method(ty.assembly, provider, "Dispose", 0)?;
        vm.invoke(dispose, &[wrapper])?;
        feed_all(&e, &mut vm)?;
        assert!(!e.audio()?.clip_feeders.contains_key(&p));
    }
    Ok(())
}

#[test]
#[ignore = "standalone Linux Mono AudioModule, CoreModule and SharedInternalsModule"]
fn original_lts_clip_provider_offsets() -> anyhow::Result<()> {
    use crate::native::{session, bind, world};
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["SharedInternalsModule", "CoreModule", "ScriptingModule", "AudioModule"] {
        let path = dir.join(format!("UnityEngine.{name}.dll"));
        if path.is_file() {
            vm.load_assembly(&std::fs::read(path)?)?;
        }
    }
    let e = session::empty_engine_for_target(&version, [160, 90], Some(24));
    bind::install(&mut vm, &e);
    let ty = e.managed_type(&vm, "UnityEngine.AudioClip")?;
    let obj = vm.new_object(&ty)?;
    let id = {
        let mut w = e.world()?;
        let id = w.allocate_id(false);
        w.insert(&mut vm, id, obj, super::CLASS_AUDIO_CLIP, ty.clone(), "Loop".into(),
            world::Kind::Asset(world::Asset {
                source: Some(crate::native::assets::Source { file: 0, path_id: 3 }),
                fields: None,
            }))?;
        id
    };
    let open = |vm: &mut Runtime, start, end, looping, reset| {
        vm.invoke_static(ty.assembly,
            "UnityEngine.Experimental.Audio.AudioClipExtensionsInternal",
            "Internal_CreateAudioClipSampleProvider",
            &[Value::Object(obj), Value::I64(start), Value::I64(end), Value::I32(looping),
              Value::I32(0), Value::I32(reset)])
    };
    assert!(open(&mut vm, 0, 0, 0, 0).unwrap_err().to_string().contains("Current state: 0"));
    {
        let mut audio = e.audio()?;
        audio.imported.insert(id, super::loading::State::Ready(None));
        audio.runtime_clips.insert(id, super::clip::Resident {
            frames: 4, channels: 1, rate: 24000,
            samples: std::sync::Arc::new(vec![0.25, -0.5, 0.75, -1.0]),
        });
    }
    for (start, end, looping, reset, wanted) in [
        (1, -1, 0, 0, vec![-0.5, 0.75]),
        (1, 3, 1, 0, vec![-0.5, 0.75, -0.5, 0.75, -0.5]),
        (1, 3, 1, 1, vec![-0.5, 0.75, 0.25, -0.5, 0.75]),
        (2, 0, 0, 1, vec![0.75, -1.0]),
        (0, i64::MIN, 1, 1, vec![]),
    ] {
        let p = open(&mut vm, start, end, looping, reset)?.unwrap().as_i32()?;
        let speed = |vm: &mut Runtime| vm.invoke_static(ty.assembly,
            "UnityEngine.Experimental.Audio.AudioSampleProviderExtensionsInternal",
            "InternalGetAudioSampleProviderSpeed", &[Value::I32(p)]);
        assert_eq!(speed(&mut vm)?, Some(Value::F32(1.0)));
        feed_all(&e, &mut vm)?;
        assert_eq!(provider::take_samples(&e, p, 5)?, Some(wanted));
        provider::remove(&e, p)?;
        assert!(speed(&mut vm).unwrap_err().to_string().contains("Invalid provider."));
        feed_all(&e, &mut vm)?;
        assert!(!e.audio()?.clip_feeders.contains_key(&p));
    }
    Ok(())
}
