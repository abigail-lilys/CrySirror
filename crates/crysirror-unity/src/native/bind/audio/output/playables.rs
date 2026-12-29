// SPDX-License-Identifier: MPL-2.0
//! A graph clip shares an AudioSource's target settings, never its primary
//! transport. Keep its channel separate even when both play the same clip.
use super::*;
pub(super) use crate::native::bind::playables::audio_clip::observe;
use crate::native::bind::playables::audio_clip::{Plan, plans};

pub(super) struct Track {
    plan: Plan,
    pub(super) voice: Voice,
    submitted: bool,
    epoch: f64,
}

impl Track {
    pub(super) fn controls(&self, c: &mut Controls) -> Result<()> {
        ensure!(
            self.plan.speed >= 0.,
            "reverse playable playback requires reverse sample transport"
        );
        c.gain = (c.gain * self.plan.gain).clamp(0., 16.);
        c.pan = (c.pan + self.plan.pan * 0.5).clamp(0., 1.);
        if self.plan.speed > 0. {
            c.rate *= self.plan.speed;
        }
        c.looping = self.plan.looping;
        Ok(())
    }
}

impl Output {
    pub(super) fn sync_playables(&mut self, e: &Engine, now: f64) -> Result<()> {
        let plans = plans(e)?;
        if plans.is_empty() && self.playables.is_empty() {
            return Ok(());
        }
        let mut old = std::mem::take(&mut self.playables);
        for plan in plans {
            let id = plan.id;
            let mut t = match old.remove(&id) {
                Some(mut t)
                    if (t.plan.source, t.plan.clip, t.plan.serial)
                        == (plan.source, plan.clip, plan.serial) =>
                {
                    t.plan = plan;
                    t
                }
                _ => {
                    observe(id, plan.serial, None)?;
                    let mut voice = Voice::default();
                    voice.cursor = plan.start;
                    voice.clip = Some(plan.clip);
                    voice.playing = true;
                    Track {
                        plan,
                        voice,
                        submitted: false,
                        epoch: now,
                    }
                }
            };
            if let Some(source) = e.audio()?.voices.get(&t.plan.source) {
                t.voice.route = source.route;
            }
            let paused = t.plan.paused || (t.plan.end > 0. && now >= t.epoch + t.plan.end);
            t.voice.paused_at = paused.then_some(now);
            if !t.submitted && !paused && now >= t.epoch + t.plan.delay {
                let revision = u64::from(self.next) + 1;
                self.start(e, t.plan.source, t.plan.clip, revision, 1., false)?;
                self.channels.last_mut().unwrap().playable = Some((id, t.plan.serial));
                t.voice.revision = revision;
                t.submitted = true;
            }
            self.playables.insert(id, t);
        }
        for (id, t) in old {
            observe(id, t.plan.serial, None)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use crysirror_audio::channels::ChannelAudio;
    use crysirror_core::{
        Error, Result as H,
        service::{AudioPlaybackInfo, FileSystem},
        state::Command,
    };
    use crysirror_dotnet::clr::{Runtime, Value, value::ManagedByRef};
    use std::{env, fs, path::PathBuf};
    #[derive(Default)]
    struct Mixer(ChannelAudio);
    impl FileSystem for Mixer {
        fn read(&mut self, _: ClientId, _: &VfsPath) -> H<Vec<u8>> {
            Err(Error::NotFound)
        }
        fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> H<()> {
            Err(Error::ReadOnly)
        }
    }
    impl HostServices for Mixer {
        fn now_ms(&self) -> u64 {
            0
        }
        fn submit(&mut self, _: ClientId, _: &[Command]) -> H<()> {
            unreachable!()
        }
        fn submit_audio(&mut self, id: ClientId, req: AudioRequest) -> H<()> {
            self.0
                .submit(id.0, req)
                .map_err(|e| Error::Io(e.to_string()))
        }
        fn audio_info(&self, id: ClientId, c: u32) -> H<Option<AudioPlaybackInfo>> {
            self.0
                .playback_info(id.0, c)
                .map_err(|e| Error::Io(e.to_string()))
        }
        fn audio_playing(&self, id: ClientId, c: u32) -> H<bool> {
            Ok(self.0.is_playing(id.0, c))
        }
    }

    #[test]
    #[ignore = "requires original Linux 2023.2/6000.x Mono AudioModule"]
    fn original_audio_playable_pcm_position() -> Result<()> {
        run_audio_playable(false)
    }

    #[test]
    #[ignore = "requires original Linux 2023.2/6000.x Mono AudioModule"]
    fn original_audio_playable_mixer() -> Result<()> {
        run_audio_playable(true)
    }

    fn run_audio_playable(nested: bool) -> Result<()> {
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let ver = env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "mscorlib",
            "netstandard",
            "Unity.Scripting",
            "UnityEngine.SharedInternalsModule",
            "UnityEngine.ManagedKernelModule",
            "UnityEngine.ScriptingModule",
            "UnityEngine.CoreModule",
        ] {
            let p = dir.join(format!("{name}.dll"));
            if p.is_file() {
                vm.load_assembly(&fs::read(p)?)?;
            }
        }
        let module = vm.load_assembly(&fs::read(dir.join("UnityEngine.AudioModule.dll"))?)?;
        let e = session::empty_engine_for_target(&ver, [160, 90], Some(24));
        bind::install(&mut vm, &e);
        let scene = e.world()?.new_scene("Audio", "Audio.unity", 0);
        e.world()?.active_scene = scene;
        let go = bind::core::create_game_object(&e, &mut vm, None, "speaker", false)?;
        let source = vm.find_type(module, "UnityEngine.AudioSource")?;
        let id = bind::core::add_component(&e, &mut vm, go, &source)?;
        let target = e.world()?.wrapper(id)?;
        let clip_ty = vm.find_type(module, "UnityEngine.AudioClip")?;
        let clip = vm.new_object(&clip_ty)?;
        let mut fields = crate::managed::Fields::default();
        props::set_field(
            &mut fields,
            "m_Frequency",
            crate::managed::Value::Int(24000),
        );
        props::set_field(&mut fields, "m_Length", crate::managed::Value::Float(1.));
        let key = bind::material::new_asset(&e, &mut vm, clip, 83, "pulse", fields)?;
        bind::audio::set_runtime_stereo(&e, key, 24000, vec![[0.125; 2]; 24000])?;
        let graph = "UnityEngine.Playables.PlayableGraph";
        let gty = e.managed_type(&vm, graph)?;
        let core = gty.assembly;
        let g = vm.invoke_static(core, graph, "Create", &[])?.unwrap();
        let reference = |vm: &mut Runtime, name: &str, value: Value| -> Result<Value> {
            let ty = e.managed_type(vm, name)?;
            Ok(Value::ByRef(ManagedByRef::Boxed(
                vm.box_value(value, &ty)?.as_object()?,
            )))
        };
        let gr = reference(&mut vm, graph, g.clone())?;
        let node = "UnityEngine.Audio.AudioClipPlayable";
        let output = "UnityEngine.Audio.AudioPlayableOutput";
        let n = vm
            .invoke_static(
                module,
                node,
                "Create",
                &[g.clone(), Value::Object(clip), Value::I32(0)],
            )?
            .unwrap();
        let n = reference(&mut vm, node, n)?;
        let handle = vm
            .invoke(vm.find_method(module, node, "GetHandle", 0)?, &[n.clone()])?
            .unwrap();
        let ph = "UnityEngine.Playables.PlayableHandle";
        let set_weight = vm.find_method(core, ph, "SetInputWeightFromIndex", 2)?;
        let mut layers = None;
        let handle = if nested {
            let mix = "UnityEngine.Audio.AudioMixerPlayable";
            let make = |vm: &mut Runtime, count| -> Result<Value> {
                let m = vm
                    .invoke_static(
                        module,
                        mix,
                        "Create",
                        &[g.clone(), Value::I32(count), Value::I32(1)],
                    )?
                    .unwrap();
                let m = reference(vm, mix, m)?;
                Ok(vm
                    .invoke(vm.find_method(module, mix, "GetHandle", 0)?, &[m])?
                    .unwrap())
            };
            let inner = make(&mut vm, 2)?;
            let outer = make(&mut vm, 1)?;
            let n2 = vm
                .invoke_static(
                    module,
                    node,
                    "Create",
                    &[g.clone(), Value::Object(clip), Value::I32(0)],
                )?
                .unwrap();
            let n2 = reference(&mut vm, node, n2)?;
            let second = vm
                .invoke(vm.find_method(module, node, "GetHandle", 0)?, &[n2])?
                .unwrap();
            let connect = vm.find_method(core, graph, "ConnectInternal", 4)?;
            for (src, dst, index, weight) in [
                (handle, &inner, 0, 0.75),
                (second, &inner, 1, 0.5),
                (inner.clone(), &outer, 0, 0.5),
            ] {
                assert_eq!(
                    vm.invoke(
                        connect.clone(),
                        &[
                            gr.clone(),
                            src,
                            Value::I32(0),
                            dst.clone(),
                            Value::I32(index)
                        ]
                    )?,
                    Some(Value::I32(1))
                );
                let dst = reference(&mut vm, ph, dst.clone())?;
                vm.invoke(
                    set_weight.clone(),
                    &[dst, Value::I32(index), Value::F32(weight)],
                )?;
            }
            layers = Some((inner, outer.clone()));
            outer
        } else {
            handle
        };
        let name = Value::Object(vm.string("voice")?);
        let out = vm
            .invoke_static(module, output, "Create", &[g, name, target])?
            .unwrap();
        let out = reference(&mut vm, output, out)?;
        let oh = vm
            .invoke(vm.find_method(module, output, "GetHandle", 0)?, &[out])?
            .unwrap();
        let ohname = "UnityEngine.Playables.PlayableOutputHandle";
        let oh = reference(&mut vm, ohname, oh)?;
        vm.invoke(
            vm.find_method(core, ohname, "SetSourcePlayable", 2)?,
            &[oh, handle, Value::I32(0)],
        )?;
        let position = vm.find_method(module, node, "GetClipPositionSec", 0)?;
        let playing = vm.find_method(module, node, "IsChannelPlaying", 0)?;
        let receiver = std::slice::from_ref(&n);
        vm.invoke(vm.find_method(core, graph, "Play", 0)?, &[gr.clone()])?;
        vm.invoke(
            vm.find_method(core, graph, "Evaluate", 1)?,
            &[gr.clone(), Value::F32(0.5)],
        )?;
        assert_eq!(vm.invoke(position.clone(), receiver)?, Some(Value::F32(0.)));
        let mut output = Output::default();
        let mut mixer = Mixer::default();
        let client = ClientId(2);
        let pool = TaskPool::new("playable-pcm", 1, 2)?;
        let start = std::time::Instant::now();
        loop {
            output.sync(&e, &mut mixer, client, &pool)?;
            if output
                .channels
                .iter()
                .filter(|c| matches!(c.stage, Stage::Live))
                .count()
                == if nested { 2 } else { 1 }
            {
                break;
            }
            ensure!(
                start.elapsed().as_secs() < 3,
                "playable channel publication timeout"
            );
            std::thread::yield_now();
        }
        mixer.0.render(100)?;
        let peak = |m: &mut Mixer| {
            m.0.take_output()
                .into_iter()
                .rev()
                .take(512)
                .map(|f| f[0].abs())
                .fold(0f32, f32::max)
        };
        let first = peak(&mut mixer);
        assert!(first > 0.01);
        output.observe_transport(&e, &mixer, client)?;
        assert_eq!(vm.invoke(playing.clone(), receiver)?, Some(Value::I32(1)));
        let pos = vm.invoke(position.clone(), receiver)?.unwrap().as_f32()?;
        assert!((pos - 0.1).abs() < 0.001, "PCM cursor {pos}");
        assert!(!e.audio()?.voices.get(&id).is_some_and(|v| v.playing));
        if let Some((inner, outer)) = layers {
            let gains = |output: &Output| {
                let mut values = output
                    .channels
                    .iter()
                    .map(|c| (c.id, c.controls.as_ref().unwrap().gain))
                    .collect::<Vec<_>>();
                values.sort_by_key(|v| v.0);
                values
            };
            let original = gains(&output);
            let (a, b) = (original[0].0, original[1].0);
            assert_ne!(a, b);
            assert_eq!(original, vec![(a, 0.375), (b, 0.25)]);
            let outer = reference(&mut vm, ph, outer)?;
            vm.invoke(set_weight, &[outer, Value::I32(0), Value::F32(0.25)])?;
            for _ in 0..2 {
                output.sync(&e, &mut mixer, client, &pool)?;
            }
            assert_eq!(gains(&output), vec![(a, 0.1875), (b, 0.125)]);
            mixer.0.render(100)?;
            let reduced = peak(&mut mixer);
            assert!((reduced / first - 0.5).abs() < 0.02, "{first} -> {reduced}");
            output.observe_transport(&e, &mixer, client)?;
            let pos = vm.invoke(position.clone(), receiver)?.unwrap().as_f32()?;
            assert!(
                (pos - 0.2).abs() < 0.001,
                "mixer update restarted transport {pos}"
            );
            vm.invoke(
                vm.find_method(core, graph, "DisconnectInternal", 2)?,
                &[gr.clone(), inner, Value::I32(1)],
            )?;
            output.sync(&e, &mut mixer, client, &pool)?;
            assert_eq!(gains(&output), vec![(a, 0.1875)]);
            mixer.0.render(100)?;
            assert!((peak(&mut mixer) / reduced - 0.6).abs() < 0.02);
        }
        vm.invoke(vm.find_method(core, graph, "Stop", 0)?, &[gr.clone()])?;
        output.sync(&e, &mut mixer, client, &pool)?;
        assert!(output.channels.is_empty());
        assert!(output.playables.is_empty());
        mixer.0.render(100)?;
        assert!(peak(&mut mixer) < 0.00001);
        assert_eq!(vm.invoke(playing, receiver)?, Some(Value::I32(0)));
        assert_eq!(vm.invoke(position, receiver)?, Some(Value::F32(0.)));
        vm.invoke(vm.find_method(core, graph, "Destroy", 0)?, &[gr])?;
        Ok(())
    }
}
