// SPDX-License-Identifier: MPL-2.0
//! Original 4.3–5.5 Mono direct mask/depth Physics2D ray and line queries.
use super::*;

/// The mask/depth declarations are the same on every platform's player.
pub(super) fn verified(_: &Runtime, e: &Engine) -> bool {
    ["4.3", "4.5", "4.6", "4.7", "5.0", "5.1", "5.2", "5.3", "5.4", "5.5"]
        .iter()
        .any(|v| e.unity_version.starts_with(&format!("{v}.")))
}

pub(super) fn mask_depth(e: &Engine, args: &[Value]) -> R<Filter> {
    let [mask, min_depth, max_depth, ..] = args else {
        return Err(host("unexpected old Physics2D mask/depth ABI"));
    };
    Ok(Filter {
        triggers: flag2d(e, "m_QueriesHitTriggers", true)?,
        mask: Some(mask.as_i32()? as u32),
        depth: Some((f32_arg(min_depth)?, f32_arg(max_depth)?, false)),
    })
}

#[derive(Clone, Copy)]
enum Results {
    Out,
    NewArray,
    ExistingArray,
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !verified(vm, e) {
        return;
    }
    for (name, segments, results) in [
        ("INTERNAL_CALL_Internal_Raycast", false, Results::Out),
        ("INTERNAL_CALL_RaycastAll", false, Results::NewArray),
        (
            "INTERNAL_CALL_RaycastNonAlloc",
            false,
            Results::ExistingArray,
        ),
        ("INTERNAL_CALL_Internal_Linecast", true, Results::Out),
        ("INTERNAL_CALL_LinecastAll", true, Results::NewArray),
        (
            "INTERNAL_CALL_LinecastNonAlloc",
            true,
            Results::ExistingArray,
        ),
    ] {
        let arity =
            if segments { 5 } else { 6 } + usize::from(!matches!(results, Results::NewArray));
        on(vm, e, P2, &[name], arity, true, move |e, vm, a| {
            let o = e.layouts.vec2(vm, &a[0])?;
            let d = e.layouts.vec2(vm, &a[1])?;
            let next = 2 + usize::from(matches!(results, Results::ExistingArray));
            let direction = if segments { d - o } else { d };
            let (distance, mask_at) = if segments {
                (direction.length(), next)
            } else {
                (f32_arg(&a[next])?, next + 1)
            };
            let f = mask_depth(e, &a[mask_at..])?;
            let hits = if distance.is_nan()
                || distance < 0.0
                || !o.is_finite()
                || !direction.is_finite()
            {
                Vec::new()
            } else {
                let mut hits = cast(&colliders(e)?, &f, o, direction, distance, 0.0);
                if !flag2d(e, "m_QueriesStartInColliders", true)? {
                    hits.retain(|h| h.distance > 0.0);
                }
                hits
            };
            match results {
                Results::Out => {
                    let value = hit_value(e, vm, hits.first())?;
                    write_out(vm, &a[mask_at + 3], value)?;
                    Ok(None)
                }
                Results::NewArray | Results::ExistingArray => {
                    let items = hits
                        .iter()
                        .map(|h| hit_value(e, vm, Some(h)))
                        .collect::<R<Vec<_>>>()?;
                    if matches!(results, Results::ExistingArray) {
                        fill_buffer(vm, &a[2], items)
                    } else {
                        array(e, vm, HIT, items)
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use anyhow::Context;
    use crysirror_dotnet::clr::MethodHandle;
    use std::{env, fs, path::PathBuf};

    #[test]
    #[ignore = "requires verified official Win64 4.3–5.5 Mono UnityEngine.dll"]
    fn original_early_physics2d_rays_obey_depth_layer_and_array_contracts() -> anyhow::Result<()> {
        // Platform selection must preserve the old ABI. Exercise the actual
        // calls under both target settings using the same Win64 assembly.
        for target in [19, 24] {
            run_queries(target)?;
        }
        Ok(())
    }

    fn run_queries(target: i32) -> anyhow::Result<()> {
        let version = env::var("UNITY_FRAMEWORK_VERSION")?;
        let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
        let mut vm = Runtime::with_game_config(Default::default());
        let bcl = dir.join("mscorlib.dll");
        if bcl.is_file() {
            vm.load_assembly(&fs::read(bcl)?)?;
        }
        let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.dll"))?)?;
        let e = session::empty_engine_for_target(&version, [320, 180], Some(target));
        assert!(verified(&vm, &e), "{version} required original query ABI");
        assert!(!verified(
            &vm,
            &session::empty_engine_for_target("5.6.7f1", [320, 180], Some(target))
        ));
        bind::install(&mut vm, &e);
        let scene = e.world()?.new_scene("Legacy Ray", "Legacy Ray.unity", 0);
        e.world()?.active_scene = scene;
        let collider = vm.find_type(asm, "UnityEngine.CircleCollider2D")?;
        let add = |vm: &mut Runtime, name: &str, layer, at: Vec3| -> anyhow::Result<Value> {
            let go = bind::core::create_game_object(&e, vm, None, name, false)?;
            let mut w = e.world()?;
            w.go_mut(go)?.layer = layer;
            let tr = w.transform_of(go)?;
            w.set_world_position(tr, at)?;
            drop(w);
            let c = bind::core::add_component(&e, vm, go, &collider)?;
            Ok(e.world()?.wrapper(c)?)
        };
        let near = add(&mut vm, "near", 4, Vec3::new(2.0, 0.0, -2.0))?;
        let far = add(&mut vm, "far", 4, Vec3::new(6.0, 0.0, 3.0))?;
        let other = add(&mut vm, "early but excluded", 8, Vec3::new(1.0, 0.0, 0.0))?;
        let method = |vm: &Runtime, name: &str, arity| -> anyhow::Result<MethodHandle> {
            let m = vm.find_method(asm, P2, name, arity)?;
            assert!(
                vm.assembly(asm)?.method(m.token)?.body.is_some(),
                "{name} must execute original CIL"
            );
            Ok(m)
        };
        let ray = method(&vm, "Raycast", 6)?;
        let rays = method(&vm, "RaycastAll", 6)?;
        let rays_buf = method(&vm, "RaycastNonAlloc", 7)?;
        let line = method(&vm, "Linecast", 5)?;
        let lines = method(&vm, "LinecastAll", 5)?;
        let lines_buf = method(&vm, "LinecastNonAlloc", 6)?;
        let hit_ty = vm.find_type(asm, HIT)?;
        let hit_owner = vm.find_method(asm, HIT, "get_collider", 0)?;
        let hit = |vm: &mut Runtime,
                   v: &Value,
                   owner: &Value,
                   dist: f32,
                   quotient: f32|
         -> anyhow::Result<()> {
            let collider = vm
                .invoke(hit_owner.clone(), &[v.clone()])?
                .context("original collider getter")?;
            assert_eq!(collider, *owner);
            let close = |x: f32, y: f32| (x - y).abs() < 1e-5;
            // The first 4.3 UnityEngine layout has no stored distance.
            if !matches!(version.as_str(), "4.3.4" | "4.3.4f1") {
                assert!(close(member(vm, v, "m_Distance")?.as_f32()?, dist));
            }
            assert!(close(member(vm, v, "m_Fraction")?.as_f32()?, quotient));
            let point = member(vm, v, "m_Point")?;
            let normal = member(vm, v, "m_Normal")?;
            assert_eq!(e.layouts.vec2(vm, &point)?, Vec2::new(dist, 0.0));
            assert_eq!(e.layouts.vec2(vm, &normal)?, Vec2::NEG_X);
            Ok(())
        };
        let origin = e.layouts.new_vec2(&mut vm, Vec2::ZERO)?;
        let direction = e.layouts.new_vec2(&mut vm, Vec2::new(20.0, 0.0))?;
        let end = e.layouts.new_vec2(&mut vm, Vec2::new(8.0, 0.0))?;
        let mask = Value::I32(1 << 4);
        let lo = Value::F32(-4.0);
        let hi = Value::F32(4.0);
        let max = Value::F32(10.0);
        let ranged = [
            origin.clone(),
            direction.clone(),
            max.clone(),
            mask.clone(),
            lo.clone(),
            hi.clone(),
        ];
        let first = vm
            .invoke(ray.clone(), &ranged)?
            .context("original first ray hit")?;
        hit(&mut vm, &first, &near, 1.5, 0.15)?;
        let array = vm
            .invoke(rays.clone(), &ranged)?
            .context("original RaycastAll result")?;
        let both = vm.array_values(&array)?.to_vec();
        assert_eq!(both.len(), 2);
        hit(&mut vm, &both[0], &near, 1.5, 0.15)?;
        hit(&mut vm, &both[1], &far, 5.5, 0.55)?;
        let wrong_layer = vm
            .invoke(
                ray.clone(),
                &[
                    origin.clone(),
                    direction.clone(),
                    max.clone(),
                    Value::I32(1 << 8),
                    lo.clone(),
                    hi.clone(),
                ],
            )?
            .context("only alternate layer")?;
        hit(&mut vm, &wrong_layer, &other, 0.5, 0.05)?;
        let clipped = vm
            .invoke(
                ray.clone(),
                &[
                    origin.clone(),
                    direction.clone(),
                    max.clone(),
                    mask.clone(),
                    Value::F32(2.0),
                    hi.clone(),
                ],
            )?
            .context("depth selects far")?;
        hit(&mut vm, &clipped, &far, 5.5, 0.55)?;
        let miss = vm
            .invoke(
                ray,
                &[
                    origin.clone(),
                    direction.clone(),
                    Value::F32(1.0),
                    mask.clone(),
                    lo.clone(),
                    hi.clone(),
                ],
            )?
            .context("default RaycastHit2D")?;
        assert_eq!(vm.invoke(hit_owner.clone(), &[miss])?, Some(Value::Null));

        let result =
            Value::Object(vm.new_array(hit_ty.clone(), vec![both[1].clone(), both[1].clone()])?);
        let _arr = vm.root(result.as_object()?)?;
        assert_eq!(
            vm.invoke(
                rays_buf,
                &[
                    origin.clone(),
                    direction,
                    result.clone(),
                    Value::F32(3.0),
                    mask.clone(),
                    lo.clone(),
                    hi.clone()
                ]
            )?,
            Some(Value::I32(1))
        );
        let used = vm.array_values(&result)?.to_vec();
        hit(&mut vm, &used[0], &near, 1.5, 0.5)?;
        assert_eq!(
            used[1], both[1],
            "legacy non-alloc ray must not overwrite untouched suffix"
        );

        let ranged = [
            origin.clone(),
            end.clone(),
            mask.clone(),
            lo.clone(),
            hi.clone(),
        ];
        let first = vm
            .invoke(line, &ranged)?
            .context("original first line hit")?;
        hit(&mut vm, &first, &near, 1.5, 1.5 / 8.0)?;
        let array = vm
            .invoke(lines, &ranged)?
            .context("original LinecastAll result")?;
        let both = vm.array_values(&array)?.to_vec();
        assert_eq!(both.len(), 2);
        hit(&mut vm, &both[0], &near, 1.5, 1.5 / 8.0)?;
        hit(&mut vm, &both[1], &far, 5.5, 5.5 / 8.0)?;
        let result = Value::Object(vm.new_array(hit_ty, vec![both[1].clone()])?);
        let _tiny = vm.root(result.as_object()?)?;
        assert_eq!(
            vm.invoke(lines_buf, &[origin, end, result.clone(), mask, lo, hi])?,
            Some(Value::I32(1))
        );
        let first = vm.array_values(&result)?[0].clone();
        hit(&mut vm, &first, &near, 1.5, 1.5 / 8.0)?;
        eprintln!(
            "{version}: six original 2D ray/line APIs returned real colliders, correct point/normal/distance, mask/depth, bounded preserved result buffers"
        );
        Ok(())
    }
}
