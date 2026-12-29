// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::bind::audio;
use crate::native::{bind, session};
use std::{fs, path::PathBuf};

#[test]
#[ignore = "requires exact original 2023.1/2 or 6.x Linux Mono CoreModule and AudioModule"]
fn original_audio_source_clip_getters_return_live_owned_clips() -> anyhow::Result<()> {
    const SOURCE: &str = "UnityEngine.AudioSource";
    let dir = PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let scripting_module = dir.join("UnityEngine.ScriptingModule.dll");
    if scripting_module.is_file() {
        vm.load_assembly(&fs::read(scripting_module)?)?;
    }
    if let Some(support) = std::env::var_os("UNITY_SUPPORT_DIR") {
        let scripting = PathBuf::from(support).join("Unity.Scripting.dll");
        if scripting.is_file() {
            vm.load_assembly(&fs::read(scripting)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.AudioModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Audio ownership", "Audio.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "Owned audio", false)?;
    let component = vm.find_type(asm, SOURCE)?;
    let id = bind::core::add_component(&e, &mut vm, go, &component)?;
    let source = e.world()?.wrapper(id)?;
    let set = vm.find_method(asm, SOURCE, "set_clip", 1)?;
    let get = vm.find_method(asm, SOURCE, "get_clip", 0)?;
    let secondary = match version.as_str() {
        "2020.3.49f1" | "2021.3.45f2" | "2022.3.62f3" | "2023.1.22f1" => {
            assert!(vm.find_method(asm, SOURCE, "get_generatorObject", 0).is_err());
            assert!(vm.find_method(asm, SOURCE, "get_resource", 0).is_err());
            None
        }
        "2023.2.22f1" | "6000.0.85f2" | "6000.1.17f1" | "6000.2.15f1" => {
            Some(vm.find_method(asm, SOURCE, "get_resource", 0)?)
        }
        _ => Some(vm.find_method(asm, SOURCE, "get_generatorObject", 0)?),
    };
    let clip_type = vm.find_type(asm, "UnityEngine.AudioClip")?;
    let make = |vm: &mut Runtime, name: &str, sample| -> anyhow::Result<(i32, Value)> {
        let object = vm.new_object(&clip_type)?;
        let id = {
            let mut w = e.world()?;
            let id = w.allocate_id(false);
            w.insert(
                vm,
                id,
                object,
                audio::CLASS_AUDIO_CLIP,
                clip_type.clone(),
                name.into(),
                world::Kind::Asset(world::Asset {
                    source: None,
                    fields: None,
                }),
            )?;
            id
        };
        audio::set_runtime_stereo(&e, id, 48_000, vec![[sample, sample]; 16])?;
        Ok((id, Value::Object(object)))
    };
    let (a, clip_a) = make(&mut vm, "First retained clip", 0.25)?;
    let (b, clip_b) = make(&mut vm, "Second retained clip", -0.25)?;
    let _roots = [vm.root(clip_a.as_object()?)?, vm.root(clip_b.as_object()?)?];
    let read = |vm: &mut Runtime, expected: &Value| -> anyhow::Result<()> {
        assert_eq!(
            vm.invoke(get.clone(), &[source.clone()])?,
            Some(expected.clone())
        );
        if let Some(h) = &secondary {
            assert_eq!(
                vm.invoke(h.clone(), &[source.clone()])?,
                Some(expected.clone())
            );
        }
        Ok(())
    };
    read(&mut vm, &Value::Null)?;
    vm.invoke(set.clone(), &[source.clone(), clip_a.clone()])?;
    read(&mut vm, &clip_a)?;
    if let Ok(registered) = vm.find_method(asm, SOURCE, "get_isRegisteredWithAudioManager", 0) {
        let this = std::slice::from_ref(&source);
        for active in [true, false, true] {
            e.world()?.go_mut(go)?.active_self = active;
            audio::activate_sources(&e, &mut vm)?;
            assert_eq!(vm.invoke(registered.clone(), this)?, Some(Value::I32(i32::from(active))));
        }
        if let Ok(primary) = vm.find_method(asm, SOURCE, "get_isPlayingExcludingOneShots", 0) {
            let any = vm.find_method(asm, SOURCE, "get_isPlaying", 0)?;
            let check = |vm: &mut Runtime, all, main| -> anyhow::Result<()> {
                assert_eq!(vm.invoke(any.clone(), this)?, Some(Value::I32(all)));
                assert_eq!(vm.invoke(primary.clone(), this)?, Some(Value::I32(main)));
                Ok(())
            };
            audio::stop(&e, id, true)?;
            check(&mut vm, 0, 0)?;
            let helper = vm.find_method(asm, SOURCE, "PlayOneShotHelper", 3)?;
            for (value, accepted) in [(Value::Null, 0), (clip_b.clone(), 1)] {
                let out = vm.invoke(helper.clone(), &[source.clone(), value, Value::F32(0.75)])?;
                assert_eq!(out, Some(Value::I32(accepted)));
                check(&mut vm, accepted, 0)?;
            }
            audio::stop(&e, id, true)?;
            let shot = vm.find_method(asm, SOURCE, "PlayOneShot", 2)?;
            vm.invoke(shot, &[source.clone(), clip_b.clone(), Value::F32(0.5)])?;
            check(&mut vm, 1, 0)?;
            let play = vm.find_method(asm, SOURCE, "Play", 0)?;
            vm.invoke(play, this)?;
            check(&mut vm, 1, 1)?;
            for (name, expected) in [("Pause", 0), ("UnPause", 1), ("Stop", 0)] {
                let method = vm.find_method(asm, SOURCE, name, 0)?;
                vm.invoke(method, this)?;
                check(&mut vm, expected, expected)?;
            }
        }
    }
    let first = if secondary.is_some() {
        Some(e.world()?.marshal_handle(&mut vm, a)?)
    } else {
        None
    };
    for _ in 0..8 {
        vm.collect_garbage()?;
        read(&mut vm, &clip_a)?;
        if let Some(first) = first {
            assert_eq!(e.world()?.marshal_handle(&mut vm, a)?, first);
        }
    }
    vm.invoke(set.clone(), &[source.clone(), clip_b.clone()])?;
    read(&mut vm, &clip_b)?;
    if let Some(first) = first {
        let second = e.world()?.marshal_handle(&mut vm, b)?;
        assert_ne!(first, second);
        assert!(vm.gc_handle_targets(second, clip_b.as_object()?));
    }
    vm.invoke(set, &[source.clone(), Value::Null])?;
    read(&mut vm, &Value::Null)?;
    if let Some(first) = first {
        e.world()?.forget(&mut vm, a)?;
        assert!(vm.materialize_gc_handle(first).is_err());
        read(&mut vm, &Value::Null)?;
    }
    eprintln!(
        "{version}: original AudioSource clip/resource getters preserved object identity across assignment, GC, replacement and clear"
    );
    Ok(())
}
