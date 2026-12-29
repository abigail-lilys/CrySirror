// SPDX-License-Identifier: MPL-2.0
//! APIOnly output. Decode to the current presentation clock, independently
//! from speaker output. A managed event can reenter Stop or seek immediately.
use super::*;
use crate::native::bind::audio::provider;
use crysirror_audio::decoder::{AudioSource, open_reader};

pub(super) struct Stream {
    id: i32,
    source: Box<dyn AudioSource>,
    position: u64,
    ended: bool,
}
impl Stream {
    pub(super) fn release(self, e: &Engine) -> R<()> {
        provider::remove(e, self.id)
    }
    fn at(&self, time: f64) -> u64 {
        let pos = (time * self.source.sample_rate() as f64).floor() as u64;
        self.source.frame_count().map_or(pos, |n| pos.min(n))
    }
    fn seek(&mut self, pos: u64) -> R<()> {
        self.source
            .seek(pos)
            .map_err(|err| host(format!("VideoPlayer audio seek: {err:#}")))?;
        self.position = pos;
        self.ended = false;
        Ok(())
    }
}
pub(super) fn open(e: &Engine, bytes: Vec<u8>) -> R<Audio> {
    let source = match open_reader(Box::new(std::io::Cursor::new(bytes)), Some("mp4")) {
        Ok(source) => source,
        Err(err) => {
            e.warn(format!("VideoPlayer APIOnly track unavailable: {err:#}"));
            return Ok(Audio::Failed);
        }
    };
    let channels = source.channel_count().unwrap_or(2);
    if !(1..=2).contains(&channels) {
        return Err(host(format!(
            "VideoPlayer APIOnly requires mono or stereo, found {channels} channels"
        )));
    }
    let id = provider::create(e, channels as usize, source.sample_rate())?;
    Ok(Audio::Api(Stream {
        id,
        source,
        position: 0,
        ended: false,
    }))
}

pub(super) fn format(e: &Engine, id: i32, track: i32) -> R<Option<(i32, i32)>> {
    if track != 0 {
        return Ok(None);
    }
    let states = players(e)?;
    Ok(match states.get(&id).map(|p| &p.audio) {
        Some(Audio::Api(s)) => Some((
            i32::from(s.source.channel_count().unwrap_or(2)),
            s.source.sample_rate() as i32,
        )),
        _ => None,
    })
}

pub(super) fn seek(e: &Engine, id: i32) -> R<()> {
    let mut players = players(e)?;
    let Some(p) = players.get_mut(&id) else {
        return Ok(());
    };
    let Audio::Api(stream) = &mut p.audio else {
        return Ok(());
    };
    stream.seek(stream.at(p.time))?;
    provider::set_speed(e, stream.id, props::get_num(e, id, "m_PlaybackSpeed", 1.)? as f32)?;
    provider::flush(e, stream.id)
}

pub(super) fn advance(e: &Engine, vm: &mut Runtime, id: i32, looped: bool) -> R<()> {
    let (key, target) = {
        let mut players = players(e)?;
        let Some(p) = players.get_mut(&id) else {
            return Ok(());
        };
        let Audio::Api(stream) = &mut p.audio else {
            return Ok(());
        };
        let end = stream.at(p.time);
        if looped || end < stream.position {
            stream.seek(0)?;
            provider::flush(e, stream.id)?;
        }
        (stream.id, end)
    };
    provider::set_speed(e, key, props::get_num(e, id, "m_PlaybackSpeed", 1.)? as f32)?;
    let mut block = [[0.0; 2]; 2048];
    loop {
        let enabled = props::with_fields(e, id, |f, _| metadata::audible(f))?
            && props::get_num(e, id, "m_AudioOutputMode", 2.0)? == 3.0;
        let count = {
            let mut players = players(e)?;
            let Some(p) = players.get_mut(&id) else {
                return Ok(());
            };
            let Audio::Api(stream) = &mut p.audio else {
                return Ok(());
            };
            if stream.id != key
                || stream.at(p.time) != target
                || stream.ended
                || stream.position >= target
            {
                return Ok(());
            }
            let n = (target - stream.position).min(block.len() as u64) as usize;
            let count = stream
                .source
                .read(&mut block[..n])
                .map_err(|err| host(format!("VideoPlayer audio read: {err:#}")))?;
            if count == 0 {
                stream.ended = true;
                return Ok(());
            }
            stream.position += count as u64;
            count
        };
        if enabled {
            provider::video_frames(e, vm, key, &block[..count])?;
        }
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !provider::supported(&e.unity_version) {
        return;
    }
    on(
        vm,
        e,
        "UnityEngine.Experimental.Video.VideoPlayerExtensions",
        &["InternalGetAudioSampleProviderId"],
        2,
        true,
        |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            if a[1].as_i32()? != 0 {
                return Err(host("APIOnly supports the first video audio track"));
            }
            if props::get_num(e, id, "m_AudioOutputMode", 2.0)? != 3.0 {
                return Err(host("APIOnly output required"));
            }
            let players = players(e)?;
            let stream = players
                .get(&id)
                .filter(|p| p.prepared)
                .and_then(|p| match &p.audio {
                    Audio::Api(s) => Some(s.id),
                    _ => None,
                });
            Ok(Some(Value::I32(stream.unwrap_or(0))))
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use std::{fs, path::PathBuf};

    use crysirror_core::path::{Mount, VfsPath};
    struct Media(Vec<u8>);
    impl crysirror_core::service::ClientStorage for Media {
        fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            if path.mount() == Mount::Asset && path.relative() == "pulse.mp4" {
                return Ok(self.0.clone());
            }
            Err(crysirror_core::Error::NotFound)
        }
        fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
            Err(crysirror_core::Error::ReadOnly)
        }
        fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
            Err(crysirror_core::Error::ReadOnly)
        }
        fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
            Ok(vec![])
        }
    }

    struct Pictures(crysirror_video::VideoInfo, u64);
    impl crysirror_video::VideoStream for Pictures {
        fn info(&self) -> &crysirror_video::VideoInfo {
            &self.0
        }
        fn next_frame(&mut self) -> anyhow::Result<Option<crysirror_video::Frame>> {
            if self.1 >= 4 {
                return Ok(None);
            }
            let index = self.1;
            self.1 += 1;
            Ok(Some(crysirror_video::Frame {
                pts_ms: index * 500,
                width: 2,
                height: 2,
                rgba: [index as u8, 0, 0, 255].repeat(4),
            }))
        }
        fn rewind(&mut self) -> anyhow::Result<()> {
            self.1 = 0;
            Ok(())
        }
    }
    fn pictures() -> anyhow::Result<crysirror_video::Player> {
        let info = crysirror_video::VideoInfo {
            container: crysirror_video::Container::Avi,
            width: 2,
            height: 2,
            fps: Some(2.),
        };
        crysirror_video::Player::new(Box::new(Pictures(info, 0)), false)
    }

    // A stereo PCM pulse followed by silence. Go through the shared packet
    // decoder, including seek and end of stream, without any retail media.
    fn wave() -> Vec<u8> {
        let len = 10000u32 * 4;
        let mut v = b"RIFF".to_vec();
        v.extend((36 + len).to_le_bytes());
        v.extend(b"WAVEfmt ");
        v.extend(16u32.to_le_bytes());
        v.extend(1u16.to_le_bytes());
        v.extend(2u16.to_le_bytes());
        v.extend(8000u32.to_le_bytes());
        v.extend(32000u32.to_le_bytes());
        v.extend(4u16.to_le_bytes());
        v.extend(16u16.to_le_bytes());
        v.extend(b"data");
        v.extend(len.to_le_bytes());
        for n in [8192i16, -16384, 16384, -8192] {
            v.extend(n.to_le_bytes());
        }
        v.resize(44 + len as usize, 0);
        v
    }

    #[test]
    #[ignore = "requires Unity 2018.2 and 2019.4 modules and the AudioFrames harnesses"]
    fn audio_frames() -> anyhow::Result<()> {
        let root = PathBuf::from(std::env::var_os("LEGACY_GUI_PROBES").unwrap());
        check_frames(&root, &["2018.2.21f1", "2019.4.9f1"], None)
    }

    #[test]
    #[ignore = "UNITY_MONO_FRAMEWORKS/<version> and UNITY_MONO_AUDIO_PROBES/AudioFrames<version>.dll with pulse.mp4"]
    fn standalone_mono_audio_frames() -> anyhow::Result<()> {
        use anyhow::Context;
        let frames = PathBuf::from(
            std::env::var_os("UNITY_MONO_AUDIO_PROBES").context("UNITY_MONO_AUDIO_PROBES")?,
        );
        let modules = PathBuf::from(
            std::env::var_os("UNITY_MONO_FRAMEWORKS").context("UNITY_MONO_FRAMEWORKS")?,
        );
        check_frames(
            &frames,
            &[
                "2018.1.9f2",
                "2018.2.21f1",
                "2018.3.14f1",
                "2018.4.36f1",
                "2019.1.15f1",
                "2019.2.23f1",
                "2019.3.17f1",
                "2019.4.9f1",
                "2019.4.41f2",
            ],
            Some(&modules),
        )
    }

    fn check_frames(
        root: &std::path::Path,
        versions: &[&str],
        modules: Option<&std::path::Path>,
    ) -> anyhow::Result<()> {
        for &version in versions {
            let year = &version[..4];
            let (dir, fixture) = match modules {
                Some(path) => (path.join(version), version),
                None => (
                    PathBuf::from(std::env::var_os(format!("UNITY_MODULES_{year}")).unwrap()),
                    year,
                ),
            };
            let mut vm = Runtime::with_game_config(Default::default());
            for module in ["CoreModule", "AudioModule", "VideoModule"] {
                vm.load_assembly(&fs::read(dir.join(format!("UnityEngine.{module}.dll")))?)?;
            }
            let dsp_graph = year == "2019" && version != "2019.1.15f1";
            if dsp_graph {
                vm.load_assembly(&fs::read(dir.join("UnityEngine.DSPGraphModule.dll"))?)?;
            }
            let probe =
                vm.load_assembly(&fs::read(root.join(format!("AudioFrames{fixture}.dll")))?)?;
            let mut e = session::empty_engine(version, [640, 480]);
            std::sync::Arc::get_mut(&mut e).unwrap().storage =
                std::sync::Arc::new(Media(fs::read(root.join("pulse.mp4"))?));
            bind::install(&mut vm, &e);
            crate::burst::install(&mut vm);
            let scene = e.world()?.new_scene("Media", "Media.unity", 0);
            e.world()?.active_scene = scene;
            let go = bind::core::create_game_object(&e, &mut vm, None, "Video", false)?;
            let ty = e.managed_type(&mut vm, VP)?;
            let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
            let video = [e.world()?.wrapper(id)?];
            vm.invoke_static(probe, "AudioFrames", "Configure", &video)?;
            let audio = open(&e, wave())?;
            assert!(matches!(audio, Audio::Api(_)));
            players(&e)?.insert(
                id,
                Playback {
                    player: Some(pictures()?),
                    prepared: true,
                    playing: true,
                    paused: false,
                    started: true,
                    time: 0.,
                    reported: false,
                    announced: None,
                    texture: None,
                    audio,
                },
            );
            let check = |vm: &mut Runtime, name: &str, args: &[Value]| -> anyhow::Result<()> {
                eprintln!("{version} AudioFrames.{name}");
                assert_eq!(
                    vm.invoke_static(probe, "AudioFrames", name, args)?,
                    Some(Value::I32(0)),
                    "{version} {name}"
                );
                Ok(())
            };
            check(&mut vm, "Begin", &video)?;
            let tick = |vm: &mut Runtime, frames: u32| -> R<()> {
                e.clock.lock().unwrap().delta = frames as f32 / 8000.;
                super::super::frame(&e, vm)
            };
            tick(&mut vm, 1)?;
            vm.invoke(vm.find_method(ty.assembly, VP, "Pause", 0)?, &video)?;
            super::super::frame(&e, &mut vm)?;
            check(&mut vm, "First", &[])?;
            vm.invoke(vm.find_method(ty.assembly, VP, "Play", 0)?, &video)?;
            tick(&mut vm, 1)?;
            check(&mut vm, "Consume", &[])?;
            tick(&mut vm, 8192)?;
            tick(&mut vm, 3)?;
            check(&mut vm, "Full", &[])?;
            let pixel = || -> R<u8> {
                let tex = players(&e)?[&id].texture.as_ref().unwrap().0;
                Ok(e.gfx()?.textures[&tex].rgba[0])
            };
            assert_eq!(pixel()?, 2);
            check(&mut vm, "SeekTime", &video)?;
            assert_eq!(pixel()?, 1);
            check(&mut vm, "SeekStart", &video)?;
            assert_eq!(pixel()?, 0);
            tick(&mut vm, 1)?;
            check(&mut vm, "FirstAgain", &[])?;
            check(&mut vm, "Finish", &video)?;
            assert!(players(&e)?.is_empty());
            let second = open(&e, wave())?;
            let Audio::Api(stream) = &second else {
                unreachable!()
            };
            let second_id = stream.id;
            players(&e)?.insert(
                id,
                Playback {
                    player: Some(pictures()?),
                    prepared: true,
                    playing: false,
                    paused: false,
                    started: false,
                    time: 0.,
                    reported: false,
                    announced: None,
                    texture: None,
                    audio: second,
                },
            );
            if dsp_graph {
                let dsp = "Unity.Audio.DSPSampleProviderInternal";
                let module = e.managed_type(&vm, dsp)?.assembly;
                for (name, expected) in [
                    ("Internal_GetChannelCountById", 2),
                    ("Internal_GetSampleRateById", 8000),
                ] {
                    assert_eq!(
                        vm.invoke_static(module, dsp, name, &[Value::I32(second_id)])?,
                        Some(Value::I32(expected))
                    );
                }
            }
            check(&mut vm, "SwitchOff", &video)?;
            check(&mut vm, "OpenFile", &video)?;
            let start = pixel()?;
            tick(&mut vm, 512)?;
            check(&mut vm, "ReadTone", &[])?;
            check(&mut vm, "Rewind", &video)?;
            assert_eq!(pixel()?, start);
            tick(&mut vm, 512)?;
            check(&mut vm, "ReadTone", &[])?;
            check(&mut vm, "Swap", &video)?;
            tick(&mut vm, 512)?;
            check(&mut vm, "ReadTone", &[])?;
            vm.invoke(vm.find_method(ty.assembly, VP, "Stop", 0)?, &video)?;
            assert!(players(&e)?.is_empty());
            if year == "2019" {
                let name = "UnityEngine.Experimental.Audio.AudioSampleProvider";
                let ty = e.managed_type(&mut vm, name)?;
                let provider = vm
                    .invoke_static(
                        ty.assembly,
                        name,
                        "Create",
                        &[Value::I32(1), Value::I32(48000)],
                    )?
                    .unwrap();
                let samples = vm
                    .invoke_static(probe, "AudioFrames", "Samples", &[])?
                    .unwrap();
                let args = [provider, samples];
                let method = vm.find_method(ty.assembly, name, "QueueSampleFrames", 1)?;
                assert_eq!(vm.invoke(method, &args)?, Some(Value::I32(3)));
                check(&mut vm, "ReadBack", &args)?;
            }
        }
        Ok(())
    }
}
