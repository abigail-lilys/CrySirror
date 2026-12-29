// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};
use crysirror_dotnet::clr::value::ManagedByRef;
use std::{fs, path::PathBuf, sync::Arc};

#[test]
#[ignore = "requires original Unity 2022.3+ Linux Mono modules"]
fn original_group_sort_and_batch_filter() -> anyhow::Result<()> {
    let dir = PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for lib in [
        "Unity.Scripting",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
    ] {
        let path = dir.join(format!("{lib}.dll"));
        if path.exists() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let mut e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    Arc::get_mut(&mut e).unwrap().sorting_layers = vec![
        ("Behind".into(), 987),
        ("Default".into(), 0),
        ("Ahead".into(), 123),
    ];
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Groups", "groups.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "group", false)?;
    let ty = vm.find_type(asm, SG)?;
    let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
    let group = e.world()?.wrapper(id)?;
    let read = |vm: &mut Runtime, name: &str| -> R<i32> {
        let method = vm.find_method(asm, SG, name, 0)?;
        vm.invoke(method, std::slice::from_ref(&group))?
            .unwrap()
            .as_i32()
    };
    for (layer, order, expected) in [
        (987, 0x8000, 0x7fff0000u32),
        (0, -1, 0x80007fff),
        (123, 0x10003, 0x80018003),
    ] {
        for (method, value) in [("set_sortingLayerID", layer), ("set_sortingOrder", order)] {
            let set = vm.find_method(asm, SG, method, 1)?;
            vm.invoke(set, &[group.clone(), Value::I32(value)])?;
        }
        assert_eq!(read(&mut vm, "get_sortingOrder")?, order as i16 as i32);
        // Added to 2022.3 LTS after 2023.1 had branched.
        if version.starts_with("2023.1.") {
            assert!(vm.find_method(asm, SG, "get_sortingKey", 0).is_err());
        } else {
            assert_eq!(read(&mut vm, "get_sortingKey")? as u32, expected);
        }
    }
    if e.since(6000, 3) {
        for flag in [true, false] {
            props::update_fields(&e, id, |f| {
                props::set_field(f, "m_Sort3DAs2D", crate::managed::Value::Bool(flag));
                props::set_field(f, "m_SortAtRoot", crate::managed::Value::Bool(!flag));
            })?;
            assert_eq!(read(&mut vm, "get_sort3DAs2D")?, i32::from(flag));
        }
    }
    if e.since(2023, 2) {
        const FILTER: &str = "UnityEngine.Rendering.BatchFilterSettings";
        let ty = vm.find_type(asm, FILTER)?;
        let empty = vm.default_value(&ty)?;
        let this = Value::ByRef(ManagedByRef::Boxed(vm.box_value(empty, &ty)?.as_object()?));
        let get = vm.find_method(asm, FILTER, "get_sceneCullingMask", 0)?;
        let set = vm.find_method(asm, FILTER, "set_sceneCullingMask", 1)?;
        for value in [None, Some(0), Some(0x100000003)] {
            if let Some(mask) = value {
                vm.invoke(set.clone(), &[this.clone(), Value::I64(mask)])?;
            }
            assert_eq!(
                vm.invoke(get.clone(), std::slice::from_ref(&this))?,
                Some(Value::I64(value.unwrap_or(0xe000000000000000u64 as i64)))
            );
        }
    }
    Ok(())
}

#[cfg(feature = "il2cpp-guest")]
#[test]
#[ignore = "UNITY_TEXT_LINUX requires Unity 6000.7.0f1 Linux release"]
fn linux_player_sorting_reference() -> Result<(), Box<dyn std::error::Error>> {
    let (mut m, base) = bind::textcore_guest::player_image()?;
    m.start()?;
    let group = m.alloc(0x100)?;
    m.write(group, &[0; 0x100])?;
    // Addresses from the CoreModule ICall registration pairs in this release.
    for layer in [-32768, -1, 0, 1, 32767] {
        for order in [-32768, -123, 0, 123, 32767] {
            m.w32(group + 0x38, (layer as u16 as u32) | ((order as u32) << 16))?;
            m.set(7, group);
            assert_eq!(
                m.call(base + 0x2d6e970, &[])? as u32,
                packed_key(layer, order)
            );
        }
    }
    for bit in [0, 1] {
        m.w32(group + 0x3c, (bit << 16) | (1 - bit))?;
        m.set(7, group);
        assert_eq!(m.call(base + 0x2d6e9b0, &[])? as u32, bit);
    }
    assert_eq!(
        m.call(base + 0x2d95610, &[])?,
        bind::batch_renderer_group::DEFAULT_SCENE_MASK
    );
    Ok(())
}
