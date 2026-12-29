// SPDX-License-Identifier: MPL-2.0
//! SpriteMaskUtility in Linux 2023.2 (0x830380) checks active owners and
//! Renderer.GetEnabled. The 2022.3 range helper (0x8c1bf0) tests the two
//! custom endpoints separately, not an intersection of closed intervals.
use super::{misc_core, on, physics::member};
use crate::native::{
    Engine, R, Shared,
    loader::ASSET_SCENE,
    math::{boolean, deref},
    world::Kind,
};
use crysirror_dotnet::clr::Runtime;

fn present(e: &Engine, range: Option<(i32, i32)>) -> R<bool> {
    let world = e.world()?;
    for &id in world.component_ids(331) {
        let Kind::Component(c) = &world.obj(id)?.kind else {
            continue;
        };
        if !c.enabled || world.go(c.go)?.scene == ASSET_SCENE || !world.active_in_hierarchy(c.go) {
            continue;
        }
        let Some((lo, hi)) = range else {
            return Ok(true);
        };
        let inside = |key: &str| {
            let id = c.fields.int(key).unwrap_or(0) as i32;
            (lo..=hi).contains(&misc_core::layer_value_from_id(e, id))
        };
        if c.fields.bool("m_IsCustomRangeActive").unwrap_or(false) {
            if inside("m_FrontSortingLayerID") || inside("m_BackSortingLayerID") {
                return Ok(true);
            }
        } else if inside("m_SortingLayerID") {
            return Ok(true);
        }
    }
    Ok(false)
}
const UTILITY: &str = "UnityEngine.SpriteMaskUtility";
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Ok(ty) = e.managed_type(vm, UTILITY) else {
        return;
    };
    if vm
        .find_method(ty.assembly, UTILITY, "HasSpriteMaskInScene", 0)
        .is_ok()
    {
        on(
            vm,
            e,
            UTILITY,
            &["HasSpriteMaskInScene"],
            0,
            true,
            |e, _, _| Ok(boolean(present(e, None)?)),
        );
    }
    if vm
        .find_method(
            ty.assembly,
            UTILITY,
            "HasSpriteMaskInLayerRange_Injected",
            1,
        )
        .is_ok()
    {
        on(
            vm,
            e,
            UTILITY,
            &["HasSpriteMaskInLayerRange_Injected"],
            1,
            true,
            |e, vm, a| {
                let range = deref(vm, &a[0])?;
                let bound =
                    |name| -> R<i32> { Ok(member(vm, &range, name)?.as_i32()? as i16 as i32) };
                Ok(boolean(present(
                    e,
                    Some((bound("m_LowerBound")?, bound("m_UpperBound")?)),
                )?))
            },
        );
    }
}

#[test]
#[ignore = "original Mono SpriteMaskModule"]
fn original_sprite_mask_presence() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::Value;
    let d = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(d.join("UnityEngine.CoreModule.dll"))?)?;
    let asm = vm.load_assembly(&std::fs::read(d.join("UnityEngine.SpriteMaskModule.dll"))?)?;
    let v = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut e = session::empty_engine_for_target(&v, [80, 60], Some(24));
    let engine = std::sync::Arc::get_mut(&mut e).unwrap();
    engine.sorting_layers = vec![
        ("Below".into(), 30),
        ("Default".into(), 0),
        ("Above".into(), 10),
    ]
    .into();
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("mask", "mask.unity", 0);
    e.world()?.active_scene = scene;
    let short = v.starts_with("2023.2.");
    let query = |vm: &mut Runtime, lo, hi| -> anyhow::Result<bool> {
        let found = if short {
            vm.invoke_static(asm, UTILITY, "HasSpriteMaskInScene", &[])?
        } else {
            let arg = bind::physics::named(
                &e,
                vm,
                "UnityEngine.Rendering.SortingLayerRange",
                &[
                    ("m_LowerBound", Value::I32(lo)),
                    ("m_UpperBound", Value::I32(hi)),
                ],
            )?;
            vm.invoke_static(asm, UTILITY, "HasSpriteMaskInLayerRange", &[arg])?
        };
        Ok(found.unwrap().as_i32()? != 0)
    };
    assert!(!query(&mut vm, 0, 0)?);
    let go = bind::core::create_game_object(&e, &mut vm, None, "mask", false)?;
    let ty = vm.find_type(asm, "UnityEngine.SpriteMask")?;
    let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
    assert!(query(&mut vm, 0, 0)?);
    e.world()?.go_mut(go)?.active_self = false;
    assert!(!query(&mut vm, 0, 0)?);
    e.world()?.go_mut(go)?.active_self = true;
    if let Kind::Component(c) = &mut e.world()?.obj_mut(id)?.kind {
        c.enabled = false;
    }
    assert!(!query(&mut vm, 0, 0)?);
    if !short {
        if let Kind::Component(c) = &mut e.world()?.obj_mut(id)?.kind {
            c.enabled = true;
        }
        let obj = e.world()?.wrapper(id)?;
        for (name, num) in [
            ("set_frontSortingLayerID", 10),
            ("set_backSortingLayerID", 30),
            ("set_isCustomRangeActive", 1),
        ] {
            let m = vm.find_method(asm, "UnityEngine.SpriteMask", name, 1)?;
            vm.invoke(m, &[obj.clone(), Value::I32(num)])?;
        }
        assert!(query(&mut vm, -1, -1)?);
        assert!(query(&mut vm, 1, 1)?);
        assert!(!query(&mut vm, 0, 0)?);
        assert!(!query(&mut vm, 2, 1)?);
    }
    Ok(())
}
