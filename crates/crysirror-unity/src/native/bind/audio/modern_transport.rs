// SPDX-License-Identifier: MPL-2.0
//! Recent Mono AudioSource control calls with the session's live transport.
use super::{CLASS_AUDIO_SOURCE, Shared, bool_arg, boolean, host, props};
use crate::native::bind::props::mono6::{component_receiver, matches_call};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};

const SOURCE: &str = "UnityEngine.AudioSource";

#[derive(Clone, Copy)]
enum Call {
    Play,
    Stop,
    Playing,
    PlayingPrimary,
    Registered,
    Pause,
    Resume,
    ReadTime,
    ReadSamples,
    ReadPitch,
    AssignPitch,
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, asm: usize, source: &TypeHandle) {
    for (name, call, second, ret) in [
        (
            "PlayHelper_Injected",
            Call::Play,
            Some((TypeSig::U8, "System.UInt64")),
            TypeSig::Void,
        ),
        (
            "Stop_Injected",
            Call::Stop,
            Some((TypeSig::Bool, "System.Boolean")),
            TypeSig::Void,
        ),
        ("get_isPlaying_Injected", Call::Playing, None, TypeSig::Bool),
        ("get_isPlayingExcludingOneShots_Injected", Call::PlayingPrimary, None, TypeSig::Bool),
        ("get_isRegisteredWithAudioManager_Injected", Call::Registered, None, TypeSig::Bool),
        ("Pause_Injected", Call::Pause, None, TypeSig::Void),
        ("UnPause_Injected", Call::Resume, None, TypeSig::Void),
        ("get_time_Injected", Call::ReadTime, None, TypeSig::R4),
        (
            "get_timeSamples_Injected",
            Call::ReadSamples,
            None,
            TypeSig::I4,
        ),
        ("GetPitch_Injected", Call::ReadPitch, None, TypeSig::R4),
        (
            "SetPitch_Injected",
            Call::AssignPitch,
            Some((TypeSig::R4, "System.Single")),
            TypeSig::Void,
        ),
    ] {
        let mut types = vec![TypeSig::I];
        let mut names = vec!["System.IntPtr".to_owned()];
        if let Some((sig, name)) = second {
            types.push(sig);
            names.push(name.to_owned());
        }
        let Ok(m) = vm.find_method(asm, SOURCE, name, types.len()) else {
            continue;
        };
        let Ok(def) = vm.assembly(asm).and_then(|module| module.method(m.token)) else {
            continue;
        };
        if def.owner != source.token
            || !matches_call(def, &types, &ret)
            || vm.has_any_binding(SOURCE, name, types.len(), true)
        {
            continue;
        }
        let (e, source) = (e.clone(), source.clone());
        vm.bind(
            MethodKey {
                type_name: SOURCE.to_owned(),
                name: name.to_owned(),
                is_static: true,
                parameter_types: names,
            },
            move |vm, args| {
                if args.len() != types.len() {
                    return Err(host("wrong AudioSource native arity"));
                }
                let this = component_receiver(&e, vm, &source, CLASS_AUDIO_SOURCE, &args[0])?;
                let id = e.world()?.id(&this)?;
                match call {
                    Call::Play => {
                        // The original legacy UInt64 delay counts 44.1 kHz samples.
                        let frames = args[1].as_i64()? as u64;
                        super::play(&e, vm, id, frames as f64 / 44100.0)?;
                        Ok(None)
                    }
                    Call::Stop => {
                        super::stop(&e, id, bool_arg(&args[1])?)?;
                        Ok(None)
                    }
                    Call::Playing => Ok(boolean(super::is_playing(&e, id)?)),
                    Call::PlayingPrimary => Ok(boolean(super::playing(&e, id, false)?)),
                    Call::Registered => Ok(boolean(e.audio()?.active_sources.contains(&id))),
                    Call::Pause | Call::Resume => {
                        super::set_paused(&e, id, matches!(call, Call::Pause))?;
                        Ok(None)
                    }
                    Call::ReadTime | Call::ReadSamples => {
                        Ok(Some(super::observed_playback_position(
                            &e,
                            id,
                            matches!(call, Call::ReadSamples),
                        )?))
                    }
                    Call::ReadPitch => Ok(Some(Value::F32(
                        props::get_num(&e, id, "m_Pitch", 1.0)? as f32,
                    ))),
                    Call::AssignPitch => {
                        let pitch = super::f32_arg(&args[1])?;
                        if !pitch.is_finite() || pitch < 0.0 {
                            return Err(host(
                                "reverse/nonfinite AudioSource pitch is not supported",
                            ));
                        }
                        super::set_pitch(&e, id, pitch.min(3.0), true)?;
                        Ok(None)
                    }
                }
            },
        );
    }
}
