// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};
use anyhow::{Context, Result};
use std::{fs, path::PathBuf};

#[test]
#[ignore = "requires exact original Linux Mono CoreModule and AudioModule"]
fn original_audio_clip_creation_and_sample_round_trip() -> Result<()> {
    let dir = PathBuf::from(std::env::var_os("UNITY_FRAMEWORK_DIR").context("framework path")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "UnityEngine.ManagedKernelModule.dll",
        "UnityEngine.ScriptingModule.dll",
    ] {
        let path = dir.join(name);
        if path.is_file() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.AudioModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let clip_type = vm.find_type(asm, CLIP)?;
    let string = vm.builtin("System.String");
    let int = vm.builtin("System.Int32");
    let bool_type = vm.builtin("System.Boolean");
    let float = vm.builtin("System.Single");
    let sample_array = vm.sz_array_type(&float)?;
    let create = vm.find_method_by_signature(
        &clip_type,
        "Create",
        &[string, int.clone(), int.clone(), int.clone(), bool_type],
    )?;
    let get =
        vm.find_method_by_signature(&clip_type, "GetData", &[sample_array.clone(), int.clone()])?;
    let set = vm.find_method_by_signature(&clip_type, "SetData", &[sample_array, int])?;
    let name = vm.string_utf16("Resident test".encode_utf16().collect())?;
    let template = [
        Value::Object(name),
        Value::I32(3),
        Value::I32(2),
        Value::I32(48_000),
        Value::I32(0),
    ];
    let wrapper = vm
        .invoke(create.clone(), &template)?
        .context("original AudioClip.Create result")?;
    let id = e.world()?.id(&wrapper)?;
    assert_eq!(e.world()?.obj(id)?.name, "Resident test");
    if let Ok(valid) = vm.find_method(asm, CLIP, "IsValidAmbisonicChannelCount", 1) {
        for n in (-1..=25).chain([i32::MIN, i32::MAX]) {
            let accepted = vm.invoke(valid.clone(), &[Value::I32(n)])?;
            assert_eq!(accepted, Some(Value::I32(i32::from(matches!(n, 4 | 9 | 16)))), "channels {n}");
        }
    }
    if let Ok(legacy) = vm.find_method(asm, CLIP, "IsLegacyFormat", 0) {
        assert_eq!(vm.invoke(legacy.clone(), std::slice::from_ref(&wrapper))?, Some(Value::I32(1)));
        let persistent = vm.new_object(&clip_type)?;
        let mut w = e.world()?;
        let imported = w.allocate_id(false);
        w.insert(&mut vm, imported, persistent, CLASS_AUDIO_CLIP, clip_type.clone(), "Imported".into(),
            world::Kind::Asset(world::Asset {
                source: Some(crate::native::assets::Source { file: 0, path_id: 7 }),
                fields: None,
            }))?;
        drop(w);
        assert_eq!(vm.invoke(legacy, &[Value::Object(persistent)])?, Some(Value::I32(0)));
    }
    for (property, expected) in [
        ("get_samples", Value::I32(3)),
        ("get_channels", Value::I32(2)),
        ("get_frequency", Value::I32(48_000)),
        ("get_loadState", Value::I32(2)),
        ("get_length", Value::F32(3.0 / 48_000.0)),
    ] {
        let getter = vm.find_method(asm, CLIP, property, 0)?;
        assert_eq!(
            vm.invoke(getter, &[wrapper.clone()])?,
            Some(expected),
            "{property}"
        );
    }
    let input = vm.new_array(
        float.clone(),
        vec![
            Value::F32(0.25),
            Value::F32(-0.5),
            Value::F32(0.75),
            Value::F32(0.5),
        ],
    )?;
    let output = vm.new_array(float, vec![Value::F32(-1.0); 6])?;
    let _buffers = [vm.root(input)?, vm.root(output)?];
    let inputs = [wrapper.clone(), Value::Object(input), Value::I32(2)];
    assert_eq!(vm.invoke(set.clone(), &inputs)?, Some(Value::I32(1)));
    assert_eq!(
        vm.invoke(
            get.clone(),
            &[wrapper.clone(), Value::Object(output), Value::I32(0)]
        )?,
        Some(Value::I32(1))
    );
    let expected = [0.75, 0.5, 0.0, 0.0, 0.25, -0.5].map(Value::F32);
    assert_eq!(vm.array_values(&Value::Object(output))?, expected);
    // A repeated write reuses the PCM. A real edit preserves the mixer snapshot.
    let snapshot = e
        .audio()?
        .runtime_clips
        .get(&id)
        .context("runtime clip")?
        .samples
        .clone();
    assert_eq!(vm.invoke(set.clone(), &inputs)?, Some(Value::I32(1)));
    assert!(std::sync::Arc::ptr_eq(&snapshot, &e.audio()?.runtime_clips[&id].samples));
    vm.write_byref(&crysirror_dotnet::clr::value::ManagedByRef::ArrayElement {
        array: input, index: 3,
    }, Value::F32(-0.875))?;
    assert_eq!(vm.invoke(set, &inputs)?, Some(Value::I32(1)));
    assert_eq!(&**e.audio()?.runtime_clips[&id].samples, &[0.75, -0.875, 0.0, 0.0, 0.25, -0.5]);
    vm.invoke(get.clone(), &[wrapper.clone(), Value::Object(output), Value::I32(0)])?;
    assert_eq!(vm.array_values(&Value::Object(output))?[1], Value::F32(-0.875));
    assert_eq!(&**snapshot, &[0.75, 0.5, 0.0, 0.0, 0.25, -0.5]);
    let count = e.world()?.objects.len();
    let mut streaming = template;
    streaming[4] = Value::I32(1);
    assert!(vm.invoke(create, &streaming).is_err());
    assert_eq!(e.world()?.objects.len(), count);
    lifecycle::destroy_now(&e, &mut vm, id)?;
    assert!(
        vm.invoke(get, &[wrapper, Value::Object(output), Value::I32(0)])
            .is_err()
    );
    assert!(!e.audio()?.runtime_clips.contains_key(&id));
    println!(
        "{version}: original AudioClip.Create, PCM wraparound, snapshot ownership and failed construction cleanup"
    );
    Ok(())
}
