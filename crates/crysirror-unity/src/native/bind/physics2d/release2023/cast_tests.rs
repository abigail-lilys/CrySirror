// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::bind::physics::named;
use crate::native::{bind, session};

#[test]
#[ignore = "requires original 2023.2 Linux Mono CoreModule and Physics2DModule"]
fn original_short_list_casts() -> anyhow::Result<()> {
    let d = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for file in [
        "mscorlib.dll",
        "netstandard.dll",
        "UnityEngine.CoreModule.dll",
    ] {
        vm.load_assembly(&std::fs::read(d.join(file))?)?;
    }
    let asm = vm.load_assembly(&std::fs::read(d.join("UnityEngine.Physics2DModule.dll"))?)?;
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [80, 60],
        Some(24),
    );
    e.clock.lock().map_err(|_| anyhow::anyhow!("clock"))?.fixed_delta = 0.02;
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Casts", "Casts.unity", 0);
    e.world()?.active_scene = scene;
    let attach = |vm: &mut Runtime, go, name: &str| -> anyhow::Result<Value> {
        let ty = vm.find_type(asm, name)?;
        let id = bind::core::add_component(&e, vm, go, &ty)?;
        Ok(e.world()?.wrapper(id)?)
    };
    let src = bind::core::create_game_object(&e, &mut vm, None, "source", false)?;
    let dst = bind::core::create_game_object(&e, &mut vm, None, "target", false)?;
    let body = attach(&mut vm, src, RB)?;
    let caster = attach(&mut vm, src, "UnityEngine.CircleCollider2D")?;
    let other = attach(&mut vm, dst, "UnityEngine.CircleCollider2D")?;
    for collider in [&caster, &other] {
        let m = vm.find_method(asm, "UnityEngine.CircleCollider2D", "set_radius", 1)?;
        vm.invoke(m, &[collider.clone(), Value::F32(0.5)])?;
    }
    let tr = e.world()?.transform_of(dst)?;
    e.world()?.set_world_position(tr, Vec3::new(5., 0., 0.))?;
    let tr = e.world()?.transform_of(src)?;
    let mut lt = vm.builtin("System.Collections.Generic.List`1");
    lt.generic_args = vec![vm.find_type(asm, HIT)?].into();
    let list = vm.new_list(&lt, vec![])?;
    let _list = vm.root(list)?;
    for (owner, receiver, base, from) in [
        (C2, &caster, "CastList", false),
        (C2, &caster, "CastFrom", true),
        (RB, &body, "CastFrom", true),
    ] {
        for (filtered, mask, expected) in [(false, 1, 1), (true, 0, 0), (true, 1, 1)] {
            let name = format!("{base}{}_Internal", if filtered { "Filtered" } else { "" });
            let mut args = vec![receiver.clone()];
            if from {
                args.push(e.layouts.new_vec2(&mut vm, Vec2::X)?);
                args.push(Value::F32(90.));
            }
            args.push(e.layouts.new_vec2(&mut vm, Vec2::X)?);
            args.push(Value::F32(8.));
            if filtered {
                let layers = named(
                    &e,
                    &mut vm,
                    "UnityEngine.LayerMask",
                    &[("m_Mask", Value::I32(mask))],
                )?;
                args.push(named(
                    &e,
                    &mut vm,
                    "UnityEngine.ContactFilter2D",
                    &[("useLayerMask", Value::I32(1)), ("layerMask", layers)],
                )?);
            }
            if owner == C2 {
                args.push(Value::I32(1));
            }
            args.push(Value::Object(list));
            let method = vm.find_method(asm, owner, &name, args.len() - 1)?;
            assert_eq!(
                vm.invoke(method, &args)?,
                Some(Value::I32(expected)),
                "{owner}.{name}"
            );
            let values = vm.list_values(list)?;
            assert_eq!(values.len(), expected as usize);
            if expected == 1 {
                let distance = member(&vm, &values[0], "m_Distance")?.as_f32()?;
                let want = if from { 3.0 } else { 4.0 };
                assert!(
                    (distance - want).abs() < 0.001,
                    "{owner}.{name} distance {distance}"
                );
            }
            assert_eq!(e.world()?.world_position(tr)?, Vec3::ZERO);
        }
    }
    Ok(())
}
