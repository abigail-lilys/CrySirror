// SPDX-License-Identifier: MPL-2.0
//! Unity AudioManager state belongs to a single player, including offline renderers.
use super::*;
use crate::native::assets::{Files, Source};
use crate::native::math::deref;

const SET: &str = "UnityEngine.AudioSettings";
const CLASSIC: &str = "UnityEngine.AudioConfiguration";
const ENHANCED: &str = "UnityEngine.EnhancedAudioConfiguration";
const RATE: i32 = 48000;
const STEREO: i32 = 2;

// Linux 6000.7.0f1, 1e514b0. These are mode indices, not channel counts.
// In particular Prologic is stereo and the public 7.1.4 mode has value 13.
fn channels(mode: i32) -> i32 {
    match mode {
        1 => 1,
        2 | 7..=9 => 2,
        3 => 4,
        4 => 5,
        5 => 6,
        6 | 10 => 8,
        11 | 13 => 12,
        12 => 14,
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Config {
    driver_mode: i32,
    speaker_mode: i32,
    buffer: i32,
    buffers: i32,
    real_voices: i32,
    virtual_voices: i32,
    // AudioFoundation, ChannelLayoutBehavior and SamplingRateBehavior.
    // DeviceNative (0) must survive a round trip, even after negotiation.
    enhanced: [i32; 3],
    pub(super) disabled: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            driver_mode: STEREO,
            speaker_mode: STEREO,
            buffer: 1024,
            buffers: 4,
            real_voices: 32,
            virtual_voices: 512,
            enhanced: [0, STEREO, RATE],
            disabled: false,
        }
    }
}

impl Config {
    pub(super) fn load(files: &Files, file: usize) -> anyhow::Result<Self> {
        let mut c = Self::default();
        let manager = &files.files[file].file;
        let Some(info) = manager.objects.iter().find(|o| o.class_id == 11) else {
            return Ok(c);
        };
        let src = Source {
            file,
            path_id: info.path_id,
        };
        if files.tree(src).is_none() || manager.format <= 9 {
            return Ok(c);
        }
        let f = files.decode(src)?;
        let field = |key, default| {
            f.int(key)
                .and_then(|v| i32::try_from(v).ok())
                .unwrap_or(default)
        };
        c.disabled = f.bool("m_DisableAudio").unwrap_or(false);
        c.speaker_mode = field("Default Speaker Mode", STEREO);
        c.real_voices = field("m_RealVoiceCount", c.real_voices);
        c.virtual_voices = field("m_VirtualVoiceCount", c.virtual_voices);
        let requested = field("m_RequestedDSPBufferSize", 0);
        let size = if requested > 0 {
            requested
        } else {
            field("m_DSPBufferSize", 0)
        };
        if (1..=RATE).contains(&size) {
            c.buffer = size;
        }
        c.enhanced = [
            field("m_AudioFoundation", 0),
            field("m_OutputChannelLayout", STEREO),
            field("m_OutputSamplingRate", RATE),
        ];
        Ok(c)
    }

    fn driver_mode(self) -> i32 {
        // The host mixer and AudioRenderer currently supply stereo PCM.
        self.driver_mode
    }

    fn mode(self) -> i32 {
        if self.enhanced[0] == 1 {
            match self.enhanced[1] {
                0 => self.driver_mode(),
                1 => 1,
                4 => 3,
                5 => 4,
                6 => 5,
                8 => 6,
                12 => 13,
                _ => STEREO,
            }
        } else {
            self.speaker_mode
        }
    }

    pub(super) fn classic(self) -> [i32; 5] {
        if self.disabled {
            return [0; 5];
        }
        [
            self.mode(),
            self.buffer,
            RATE,
            self.real_voices,
            self.virtual_voices,
        ]
    }

    fn apply_classic(&mut self, [mode, buffer, rate, real, virtual_count]: [i32; 5]) -> bool {
        if self.disabled
            || !matches!(rate, 0 | RATE)
            || !(0..=RATE).contains(&buffer)
            || real < 0
            || virtual_count < 0
        {
            return false;
        }
        if self.enhanced[0] == 1 {
            if mode != self.mode() && mode != STEREO {
                return false;
            }
            if mode != self.mode() {
                self.enhanced[1] = mode;
            }
        }
        self.speaker_mode = mode;
        if buffer > 0 {
            self.buffer = buffer;
        }
        self.real_voices = real;
        self.virtual_voices = virtual_count;
        true
    }

    fn apply_enhanced(&mut self, settings: [i32; 3]) -> bool {
        // 1e519c0 needs a live audio system. Publish only settings the output
        // can actually open. Classic keeps the dormant enhanced preferences.
        let [foundation, layout, rate] = settings;
        if self.disabled
            || !matches!(foundation, 0 | 1)
            || !matches!(layout, 0 | 1 | 2 | 4 | 5 | 6 | 8 | 12)
            || !matches!(
                rate,
                0 | 8000 | 16000 | 22050 | 24000 | 32000 | 44100 | RATE
            )
            || (foundation == 1 && (!matches!(layout, 0 | STEREO) || !matches!(rate, 0 | RATE)))
        {
            return false;
        }
        self.enhanced = settings;
        true
    }
}

impl Audio {
    pub(crate) fn dsp_disabled(&self) -> bool {
        self.config.disabled
    }

    pub(crate) fn dsp_buffer_size(&self) -> u32 {
        self.config.buffer as u32
    }
}

// Both layouts are sequential Int32/enum fields. Do not pass them through
// float components (large invalid enum values must not round to a valid one).
pub(super) fn read<const N: usize>(e: &Engine, vm: &mut Runtime, name: &str, arg: &Value) -> R<[i32; N]> {
    let layout = e.layouts.get(vm, name)?;
    let v = deref(vm, arg)?;
    let Value::Struct(s) = v else {
        return Err(host(format!("expected {name}")));
    };
    if layout.fields.len() != N || s.ty != layout.ty {
        return Err(host(format!("unsupported {name} layout")));
    }
    let mut values = [0; N];
    for (out, field) in values.iter_mut().zip(&layout.fields) {
        if let Some(value) = s.fields.get(field) {
            *out = value.as_i32()?;
        }
    }
    Ok(values)
}

fn write<const N: usize>(
    e: &Engine,
    vm: &mut Runtime,
    name: &str,
    out: &Value,
    values: [i32; N],
) -> R<()> {
    let layout = e.layouts.get(vm, name)?;
    if layout.fields.len() != N {
        return Err(host(format!("unsupported {name} layout")));
    }
    let Value::Struct(mut s) = vm.default_value(&layout.ty)? else {
        return Err(host(format!("expected {name}")));
    };
    for (field, value) in layout.fields.into_iter().zip(values) {
        s.fields.insert(field, Value::I32(value));
    }
    put(vm, out, Value::Struct(s))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const EXT: &str = "UnityEngine.AudioExtensions";
    on(
        vm,
        e,
        EXT,
        &["InternalIAudioSpeakerModeChannelCount"],
        1,
        true,
        |_, _, a| Ok(Some(Value::I32(channels(a[0].as_i32()?)))),
    );
    on(
        vm,
        e,
        EXT,
        &["InternalAudioSpeakerModeIsCapped"],
        1,
        true,
        |e, _, a| {
            // 1e514f0 compares to the driver mode (+1b4), not the selected mode.
            Ok(boolean(a[0].as_i32()? > e.audio()?.config.driver_mode()))
        },
    );
    on(
        vm,
        e,
        SET,
        &["get_driverCapabilities", "get_driverCaps"],
        0,
        true,
        |e, _, _| Ok(Some(Value::I32(e.audio()?.config.driver_mode()))),
    );
    on(
        vm,
        e,
        SET,
        &["GetSpeakerMode", "get_speakerMode"],
        0,
        true,
        |e, _, _| Ok(Some(Value::I32(e.audio()?.config.speaker_mode))),
    );
    on(vm, e, SET, &["set_speakerMode"], 1, true, |e, _, a| {
        e.audio()?.config.speaker_mode = a[0].as_i32()?;
        Ok(None)
    });
    on(
        vm,
        e,
        SET,
        &["GetEnhancedConfiguration_Injected"],
        1,
        true,
        |e, vm, a| {
            let current = e.audio()?.config.enhanced;
            write(e, vm, ENHANCED, &a[0], current)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        SET,
        &["SetEnhancedConfiguration_Injected"],
        1,
        true,
        |e, vm, a| {
            let request = read(e, vm, ENHANCED, &a[0])?;
            let ok = e.audio()?.config.apply_enhanced(request);
            if !ok {
                e.warn(format!(
                    "AudioSettings: cannot open {request:?} on this output"
                ));
            }
            Ok(boolean(ok))
        },
    );
    on(
        vm,
        e,
        SET,
        &[
            "GetConfiguration_Injected",
            "INTERNAL_CALL_GetConfiguration",
        ],
        1,
        true,
        |e, vm, a| {
            let current = e.audio()?.config.classic();
            write(e, vm, CLASSIC, &a[0], current)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        SET,
        &["SetConfiguration_Injected", "INTERNAL_CALL_Reset"],
        1,
        true,
        |e, vm, a| {
            let request = read(e, vm, CLASSIC, &a[0])?;
            let ok = e.audio()?.config.apply_classic(request);
            if !ok {
                e.warn(format!(
                    "AudioSettings: unsupported configuration {request:?}"
                ));
            }
            Ok(boolean(ok))
        },
    );
    on(vm, e, SET, &["GetDSPBufferSize"], 2, true, |e, vm, a| {
        let c = e.audio()?.config;
        put(vm, &a[0], Value::I32(c.buffer))?;
        put(vm, &a[1], Value::I32(c.buffers))?;
        Ok(None)
    });
    on(vm, e, SET, &["SetDSPBufferSize"], 2, true, |e, _, a| {
        let (frames, buffers) = (a[0].as_i32()?, a[1].as_i32()?);
        if !(1..=RATE).contains(&frames) || buffers < 1 {
            return Err(host("invalid DSP buffer size"));
        }
        let mut audio = e.audio()?;
        audio.config.buffer = frames;
        audio.config.buffers = buffers;
        Ok(None)
    });
    on(
        vm,
        e,
        SET,
        &["GetSampleRate", "get_outputSampleRate"],
        0,
        true,
        |_, _, _| Ok(Some(Value::I32(RATE))),
    );
    on(vm, e, SET, &["set_outputSampleRate"], 1, true, |e, _, a| {
        let rate = a[0].as_i32()?;
        if rate != RATE {
            e.warn(format!(
                "AudioSettings.outputSampleRate = {rate}: the mixer runs at {RATE} Hz"
            ));
        }
        Ok(None)
    });
    on(
        vm,
        e,
        SET,
        &["get_profilerCaptureFlags"],
        0,
        true,
        |_, _, _| Ok(Some(Value::I32(0))),
    );
    on(
        vm,
        e,
        SET,
        &["get_unityAudioDisabled"],
        0,
        true,
        |e, _, _| Ok(boolean(e.audio()?.config.disabled)),
    );
    on(
        vm,
        e,
        SET,
        &["set_unityAudioDisabled"],
        1,
        true,
        |e, _, a| {
            e.audio()?.config.disabled = bool_arg(&a[0])?;
            Ok(None)
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};

    #[test]
    fn audio_configuration_is_per_player() -> anyhow::Result<()> {
        let a = session::empty_engine("6000.7.0f1", [320, 180]);
        let b = session::empty_engine("6000.7.0f1", [320, 180]);
        assert!(a.audio()?.config.apply_classic([2, 256, RATE, 12, 64]));
        assert!(a.audio()?.config.apply_enhanced([1, 0, 0]));
        let before = a.audio()?.config;
        for rejected in [[1, 6, RATE], [1, 2, 44100], [2, 2, RATE], [1, i32::MAX, 0]] {
            assert!(!a.audio()?.config.apply_enhanced(rejected));
            assert_eq!(a.audio()?.config, before);
        }
        assert_eq!(a.audio()?.dsp_buffer_size(), 256);
        assert_eq!(b.audio()?.config, Config::default());
        assert_eq!(before.mode(), STEREO);
        assert_eq!(before.classic(), [2, 256, 48000, 12, 64]);
        assert_eq!(before.enhanced, [1, 0, 0]);
        Ok(())
    }

    #[test]
    fn speaker_mode_counts_and_invalid_values() {
        for (mode, expected) in [0, 1, 2, 4, 5, 6, 8, 2, 2, 2, 8, 12, 14, 12, 0]
            .into_iter()
            .enumerate()
        {
            assert_eq!(channels(mode as i32), expected);
        }
        assert_eq!(channels(i32::MIN), 0);
        assert_eq!(channels(i32::MAX), 0);
    }

    #[test]
    #[ignore = "original Linux Mono AudioModule and globalgamemanagers"]
    fn original_audio_configuration() -> anyhow::Result<()> {
        let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?).canonicalize()?;
        let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
        let mut vm = Runtime::with_game_config(Default::default());
        for name in [
            "Unity.Scripting",
            "UnityEngine.ManagedKernelModule",
            "UnityEngine.ScriptingModule",
            "UnityEngine.CoreModule",
        ] {
            let p = dir.join(format!("{name}.dll"));
            if p.is_file() {
                vm.load_assembly(&std::fs::read(p)?)?;
            }
        }
        let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.AudioModule.dll"))?)?;
        let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
        session::mount_test_assets(&e, &dir, "audio-settings")?;
        let index = e.files()?.player_file("globalgamemanagers")?;
        let files = e.files()?;
        let info = files.files[index]
            .file
            .objects
            .iter()
            .find(|o| o.class_id == 11)
            .expect("AudioManager");
        let data = files.decode(Source {
            file: index,
            path_id: info.path_id,
        })?;
        let config = Config::load(&files, index)?;
        assert_eq!(
            Some(i64::from(config.speaker_mode)),
            data.int("Default Speaker Mode")
        );
        assert_eq!(
            Some(i64::from(config.real_voices)),
            data.int("m_RealVoiceCount")
        );
        assert_eq!(
            Some(i64::from(config.virtual_voices)),
            data.int("m_VirtualVoiceCount")
        );
        drop(files);
        e.audio()?.config = config;
        bind::install(&mut vm, &e);
        let settings = vm.find_type(asm, SET)?;
        let call = |vm: &mut Runtime,
                    ty: &str,
                    method: &str,
                    args: &[Value]|
         -> anyhow::Result<Option<Value>> {
            let m = vm.find_method(asm, ty, method, args.len())?;
            Ok(vm.invoke(m, args)?)
        };
        let disabled = |vm: &mut Runtime| -> anyhow::Result<i32> {
            Ok(call(vm, SET, "get_unityAudioDisabled", &[])?
                .unwrap()
                .as_i32()?)
        };
        assert_eq!(disabled(&mut vm)?, i32::from(config.disabled));
        for b in [1, 0] {
            call(&mut vm, SET, "set_unityAudioDisabled", &[Value::I32(b)])?;
            assert_eq!(disabled(&mut vm)?, b);
        }
        let current = |vm: &mut Runtime| -> anyhow::Result<[i32; 5]> {
            let v = call(vm, SET, "GetConfiguration", &[])?.unwrap();
            Ok(read(&e, vm, CLASSIC, &v)?)
        };
        let mut classic = current(&mut vm)?;
        assert_eq!(classic, [2, 512, 48000, 28, 160]);
        if e.since(6000, 5) {
            assert_eq!(config.enhanced, [0, 6, 44100]);
        }
        classic[1] = 256;
        let ty = vm.find_type(asm, CLASSIC)?;
        let reset = vm.find_method_by_signature(&settings, "Reset", &[ty])?;
        let value = e
            .layouts
            .make(&mut vm, CLASSIC, &classic.map(|n| n as f32))?;
        assert_eq!(vm.invoke(reset, &[value])?.unwrap().as_i32()?, 1);
        assert_eq!(current(&mut vm)?, classic);
        assert_eq!(e.audio()?.dsp_buffer_size(), 256);
        let ext = "UnityEngine.AudioExtensions";
        if e.since(6000, 3) {
            // ChannelCount is a managed switch. The internal call is a
            // separate entry with distinct semantics for undefined modes.
            for mode in [-1, 0, 1, 2, 3, 4, 5, 6, 7, 13, i32::MAX] {
                if mode == 13 && !e.since(6000, 6) {
                    continue;
                }
                let raw = call(
                    &mut vm,
                    ext,
                    "InternalIAudioSpeakerModeChannelCount",
                    &[Value::I32(mode)],
                )?
                .unwrap()
                .as_i32()?;
                assert_eq!(raw, channels(mode));
                if channels(mode) == 0 {
                    let err = call(&mut vm, ext, "ChannelCount", &[Value::I32(mode)]).unwrap_err();
                    assert!(
                        err.to_string().contains("System.ArgumentException"),
                        "{err}"
                    );
                    continue;
                }
                let n = call(&mut vm, ext, "ChannelCount", &[Value::I32(mode)])?
                    .unwrap()
                    .as_i32()?;
                assert_eq!(n, channels(mode), "mode {mode}");
            }
        }
        if e.since(6000, 5) {
            let capped = "InternalAudioSpeakerModeIsCapped";
            for cap in [1, 2, 5] {
                e.audio()?.config.driver_mode = cap;
                for mode in [-1, 0, 1, 2, 3, 5, 6, 7] {
                    let v = call(&mut vm, ext, capped, &[Value::I32(mode)])?
                        .unwrap()
                        .as_i32()?;
                    assert_eq!(v, i32::from(mode > cap));
                }
            }
            e.audio()?.config.driver_mode = STEREO;
            let ty = vm.find_type(asm, ENHANCED)?;
            let reset = vm.find_method_by_signature(&settings, "Reset", &[ty])?;
            let current_enhanced = |vm: &mut Runtime| -> anyhow::Result<[i32; 3]> {
                let v = call(vm, SET, "GetEnhancedConfiguration", &[])?.unwrap();
                Ok(read(&e, vm, ENHANCED, &v)?)
            };
            assert_eq!(current_enhanced(&mut vm)?, config.enhanced);
            for (request, accept) in [
                ([0, 6, 44100], 1),
                ([1, 0, 0], 1),
                ([1, 2, RATE], 1),
                ([1, 2, 44100], 0),
                ([1, 8, RATE], 0),
            ] {
                let before = current_enhanced(&mut vm)?;
                let v = e
                    .layouts
                    .make(&mut vm, ENHANCED, &request.map(|n| n as f32))?;
                assert_eq!(vm.invoke(reset.clone(), &[v])?.unwrap().as_i32()?, accept);
                assert_eq!(
                    current_enhanced(&mut vm)?,
                    if accept == 1 { request } else { before }
                );
            }
            assert_eq!(current(&mut vm)?[0], STEREO);
        }
        // A playing voice must go silent and resume across the two native writes.
        let scene = e.world()?.new_scene("Audio", "Audio.unity", 0);
        e.world()?.active_scene = scene;
        let go = bind::core::create_game_object(&e, &mut vm, None, "speaker", false)?;
        let component = vm.find_type(asm, "UnityEngine.AudioSource")?;
        let id = bind::core::add_component(&e, &mut vm, go, &component)?;
        let clip = e.world()?.allocate_id(false);
        set_runtime_stereo(&e, clip, 48000, vec![[0.5, -0.25]; 4096])?;
        e.audio()?.voices.insert(
            id,
            Voice {
                playing: true,
                clip: Some(clip),
                ..Voice::default()
            },
        );
        let mut capture = output::capture::Capture::default();
        for off in [0, 1, 0] {
            call(&mut vm, SET, "set_unityAudioDisabled", &[Value::I32(off)])?;
            e.clock.lock().unwrap().realtime += 256. / 48000.;
            let mixed = capture.mix(&e, 256)?;
            assert_eq!(mixed[0].len(), 256);
            let frame = mixed[0][255];
            if off == 1 {
                assert!(mixed[0].iter().all(|p| *p == [0., 0.]));
            } else {
                assert!(
                    frame[0] > 0. && frame[1] < 0.,
                    "no stereo output: {frame:?}"
                );
            }
        }
        eprintln!(
            "{version}: manager {config:?} and AudioSettings configuration checks passed; PCM output/silence/resume"
        );
        Ok(())
    }

    #[cfg(feature = "il2cpp-guest")]
    #[test]
    #[ignore = "6000.7.0f1 Linux UnityPlayer.so"]
    fn original_speaker_mode_native() -> Result<(), Box<dyn std::error::Error>> {
        let (mut m, base) = bind::textcore_guest::player_image()?;
        m.start()?;
        let state = m.alloc(0x2000)?;
        let buf = state + 0x1000;
        m.w64(base + 0x3190c30, state)?;
        for cap in [0, 1, 2, 5, 6, 13] {
            m.w32(state + 0x1b4, cap as u32)?;
            m.w32(state + 0x1b8, 3)?;
            assert_eq!(m.call(base + 0x1e51b90, &[])? as i32, cap);
            assert_eq!(m.call(base + 0x1e51530, &[])? as i32, 3);
            for mode in (-1..=15).chain([i32::MIN, i32::MAX]) {
                m.set(7, mode as u32 as u64);
                assert_eq!(m.call(base + 0x1e514b0, &[])? as i32, channels(mode));
                m.set(7, mode as u32 as u64);
                assert_eq!(m.call(base + 0x1e514f0, &[])? as u8, u8::from(mode > cap));
            }
        }
        for value in [2u32, 0, 1] {
            m.set(7, value.into());
            m.call(base + 0x1e521a0, &[])?;
            assert_eq!(m.call(base + 0x1e52160, &[])? as u8, u8::from(value != 0));
        }
        m.w64(state + 0x180, 0)?;
        for request in [[0, 6, 44100], [1, 0, 0], [1, 2, 48000]] {
            for (i, n) in request.into_iter().enumerate() {
                m.w32(state + 0x33c + 4 * i as u64, n)?;
                m.w32(buf + 4 * i as u64, !n)?;
            }
            m.set(7, buf);
            assert_eq!(m.call(base + 0x1e519c0, &[])? as u8, 0);
            m.set(7, buf);
            m.call(base + 0x1e52120, &[])?;
            for (i, n) in request.into_iter().enumerate() {
                assert_eq!(m.r32(buf + 4 * i as u64)?, n);
            }
        }
        Ok(())
    }
}
