// SPDX-License-Identifier: MPL-2.0
//! Original Linux Mono AudioClip wrappers over the player-owned PCM store.
use super::{CLASS_AUDIO_CLIP, Engine, R, Shared, boolean, clip, host, props, readback, world};
use crate::native::{
    bind::{
        managed_utf16,
        props::mono6::{asset_receiver, matches_call},
    },
    lifecycle,
};
use crysirror_dotnet::clr::{Runtime, TypeHandle, Value, metadata::TypeSig, runtime::MethodKey};

const CLIP: &str = "UnityEngine.AudioClip";
const CREATE_SOUND: &str = "CreateUserSound_Injected";

fn new_clip(e: &Engine, vm: &mut Runtime, ty: &TypeHandle, direct: bool) -> R<Option<Value>> {
    let object = vm.new_object(ty)?;
    let mut w = e.world()?;
    let id = w.allocate_id(false);
    w.insert(
        vm,
        id,
        object,
        CLASS_AUDIO_CLIP,
        ty.clone(),
        String::new(),
        world::Kind::Asset(world::Asset {
            source: None,
            fields: None,
        }),
    )?;
    if direct {
        return Ok(Some(Value::Object(object)));
    }
    match w.marshal_handle(vm, id) {
        Ok(handle) => Ok(Some(Value::NativeInt(handle))),
        Err(error) => {
            w.forget(vm, id)?;
            Err(error)
        }
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, asm: usize, ty: &TypeHandle, direct: bool) {
    readback::install(vm, e, asm, ty);
    install_facts(vm, e, asm, ty);

    let construct = if direct {
        "Construct_Internal"
    } else {
        "Construct_Internal_Injected"
    };
    let construct_return = if direct {
        TypeSig::Class(ty.token)
    } else {
        TypeSig::I
    };
    let Ok(def) = vm
        .find_method(asm, CLIP, construct, 0)
        .and_then(|m| vm.assembly(asm)?.method(m.token))
    else {
        return;
    };
    if def.owner != ty.token
        || !matches_call(def, &[], &construct_return)
        || vm.has_any_binding(CLIP, construct, 0, true)
    {
        return;
    }
    let Ok(def) = vm
        .find_method(asm, CLIP, CREATE_SOUND, 6)
        .and_then(|m| vm.assembly(asm)?.method(m.token).cloned())
    else {
        return;
    };
    let Some(name_sig) = def.signature.params.get(1) else {
        return;
    };
    let (name_sig, span, name_key) = if direct {
        (TypeSig::String, None, "System.String")
    } else {
        let Some((sig, span)) = managed_utf16::parameter(vm, asm, name_sig) else {
            return;
        };
        (sig, Some(span), "UnityEngine.Bindings.ManagedSpanWrapper&")
    };
    let params = [
        TypeSig::I,
        name_sig,
        TypeSig::I4,
        TypeSig::I4,
        TypeSig::I4,
        TypeSig::Bool,
    ];
    if def.owner != ty.token
        || !matches_call(&def, &params, &TypeSig::Void)
        || vm.has_any_binding(CLIP, CREATE_SOUND, params.len(), true)
    {
        return;
    }
    let (engine, clip_type) = (e.clone(), ty.clone());
    vm.bind(MethodKey::new(CLIP, construct, &[], true), move |vm, _| {
        new_clip(&engine, vm, &clip_type, direct)
    });
    let (engine, clip_type) = (e.clone(), ty.clone());
    vm.bind(
        MethodKey::new(CLIP, CREATE_SOUND, &[
            "System.IntPtr", name_key, "System.Int32", "System.Int32", "System.Int32",
            "System.Boolean",
        ], true),
        move |vm, args| {
            let [raw, name, rest @ ..] = args else {
                return Err(host("AudioClip creation requires a receiver and name"));
            };
            let wrapper = asset_receiver(&engine, vm, &clip_type, CLASS_AUDIO_CLIP, raw)?;
            let id = engine.world()?.id(&wrapper)?;
            if !matches!(&engine.world()?.obj(id)?.kind, world::Kind::Asset(a) if a.source.is_none())
                || engine.audio()?.runtime_clips.contains_key(&id)
            {
                return Err(host("AudioClip creation requires a new runtime clip"));
            }
            let result = (|| {
                let name = match &span {
                    Some(span) => managed_utf16::read(vm, name, span, 32_768)?.unwrap_or_default(),
                    None => super::text(vm, name)?,
                };
                clip::create_resident(&engine, vm, &wrapper, name, rest)
            })();
            if result.is_err() {
                lifecycle::destroy_now(&engine, vm, id)?;
            }
            result
        },
    );
}

#[derive(Clone, Copy)]
enum ClipFact {
    Length,
    Channels,
    Frequency,
    LoadType,
    Preload,
    Ambisonic,
    LegacyFormat,
    Background,
    Samples,
    Load,
    Unload,
    State,
    Ready,
}

fn install_facts(vm: &mut Runtime, e: &Shared, a: usize, clip: &TypeHandle) {
    let Ok(load_type) = vm.find_type(a, "UnityEngine.AudioClipLoadType") else {
        return;
    };
    let load_state = vm.find_type(a, "UnityEngine.AudioDataLoadState").ok();
    const VALID: &str = "IsValidAmbisonicChannelCount";
    if let Ok(method) = vm.find_method(a, CLIP, VALID, 1)
        && let Ok(def) = vm.assembly(a).and_then(|module| module.method(method.token))
        && def.owner == clip.token && matches_call(def, &[TypeSig::I4], &TypeSig::Bool)
    {
        vm.bind(MethodKey {
            type_name: CLIP.into(),
            name: VALID.into(),
            is_static: true,
            parameter_types: vec!["System.Int32".into()],
        }, |_, args| {
            // Full-sphere ambisonics of orders one through three.
            Ok(boolean(matches!(args[0].as_i32()?, 4 | 9 | 16)))
        });
    }
    for (name, fact, ret) in [
        ("get_length_Injected", ClipFact::Length, TypeSig::R4),
        ("get_channels_Injected", ClipFact::Channels, TypeSig::I4),
        ("get_frequency_Injected", ClipFact::Frequency, TypeSig::I4),
        (
            "get_loadType_Injected",
            ClipFact::LoadType,
            TypeSig::ValueType(load_type.token),
        ),
        (
            "get_preloadAudioData_Injected",
            ClipFact::Preload,
            TypeSig::Bool,
        ),
        ("get_ambisonic_Injected", ClipFact::Ambisonic, TypeSig::Bool),
        ("IsLegacyFormat_Injected", ClipFact::LegacyFormat, TypeSig::Bool),
        (
            "get_loadInBackground_Injected",
            ClipFact::Background,
            TypeSig::Bool,
        ),
        ("get_samples_Injected", ClipFact::Samples, TypeSig::I4),
        ("LoadAudioData_Injected", ClipFact::Load, TypeSig::Bool),
        ("UnloadAudioData_Injected", ClipFact::Unload, TypeSig::Bool),
        (
            "get_loadState_Injected",
            ClipFact::State,
            load_state
                .map(|ty| TypeSig::ValueType(ty.token))
                .unwrap_or(TypeSig::Void),
        ),
        ("get_isReadyToPlay_Injected", ClipFact::Ready, TypeSig::Bool),
    ] {
        if ret == TypeSig::Void {
            continue;
        }
        let Ok(method) = vm.find_method(a, CLIP, name, 1) else {
            continue;
        };
        let Ok(def) = vm
            .assembly(a)
            .and_then(|assembly| assembly.method(method.token))
        else {
            continue;
        };
        if def.owner != clip.token
            || !matches_call(def, &[TypeSig::I], &ret)
            || vm.has_any_binding(CLIP, name, 1, true)
        {
            continue;
        }
        let (e, clip) = (e.clone(), clip.clone());
        vm.bind(
            MethodKey {
                type_name: CLIP.to_owned(),
                name: name.to_owned(),
                is_static: true,
                parameter_types: vec!["System.IntPtr".to_owned()],
            },
            move |vm, args| {
                let [clip_id] = args else {
                    return Err(host("wrong AudioClip metadata arity"));
                };
                let wrapper = asset_receiver(&e, vm, &clip, CLASS_AUDIO_CLIP, clip_id)?;
                let id = e.world()?.id(&wrapper)?;
                match fact {
                    // CheckIsNotPersistent rejects runtime-created clips as
                    // generators. Decoding a persistent clip does not change its origin.
                    ClipFact::LegacyFormat => {
                        let w = e.world()?;
                        let world::Kind::Asset(asset) = &w.obj(id)?.kind else {
                            return Err(host("expected AudioClip asset"));
                        };
                        return Ok(boolean(asset.source.is_none()));
                    }
                    ClipFact::Length => return Ok(Some(Value::F32(super::clip_length(&e, id)?))),
                    ClipFact::Samples => {
                        return Ok(Some(Value::I32(super::clip_samples_from_source(&e, id)?)));
                    }
                    ClipFact::Load => return Ok(boolean(super::load_clip_data(&e, id)?)),
                    ClipFact::Unload => return Ok(boolean(super::loading::unload(&e, id)?)),
                    ClipFact::State => return Ok(Some(Value::I32(super::loading::state(&e, id)?))),
                    ClipFact::Ready => return Ok(boolean(super::loading::state(&e, id)? == 2)),
                    _ => {}
                }
                let decoded = e
                    .audio()?
                    .runtime_clips
                    .get(&id)
                    .map(|p| (p.channels, p.rate));
                let value = match fact {
                    ClipFact::Length
                    | ClipFact::Samples
                    | ClipFact::Load
                    | ClipFact::Unload
                    | ClipFact::State
                    | ClipFact::LegacyFormat
                    | ClipFact::Ready => unreachable!("resource operation returned above"),
                    ClipFact::Channels => Value::I32(match decoded {
                        Some((channels, _)) => channels,
                        None => props::get_num(&e, id, "m_Channels", 2.0)? as i32,
                    }),
                    ClipFact::Frequency => Value::I32(match decoded {
                        Some((_, frequency)) => frequency,
                        None => props::get_num(&e, id, "m_Frequency", 44_100.0)? as i32,
                    }),
                    ClipFact::LoadType => {
                        Value::I32(props::get_num(&e, id, "m_LoadType", 0.0)? as i32)
                    }
                    ClipFact::Preload => Value::I32(i32::from(
                        props::get_num(&e, id, "m_PreloadAudioData", 1.0)? != 0.0,
                    )),
                    ClipFact::Ambisonic => Value::I32(i32::from(
                        props::get_num(&e, id, "m_Ambisonic", 0.0)? != 0.0,
                    )),
                    ClipFact::Background => Value::I32(i32::from(
                        props::get_num(&e, id, "m_LoadInBackground", 0.0)? != 0.0,
                    )),
                };
                Ok(Some(value))
            },
        );
    }
}

#[cfg(test)]
#[path = "modern_clip_tests.rs"]
mod tests;
