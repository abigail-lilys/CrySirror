// SPDX-License-Identifier: MPL-2.0
//! Per-world drawing state. The player's definition writer (Linux 6000.7,
//! 0x14bcb6f–0x14bcc17) calls the live setters in sequence. Share their
//! validation and storage, including the version-specific palette layout.
//! Submitting debug primitives and allocating draw buffers are separate APIs.
use super::*;

impl Draw {
    fn get(&self, name: &str) -> R<Value> {
        self.0
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .ok_or_else(|| host(format!("PhysicsWorldDefinition missing {name}")))
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared, api: Api) {
    // Api::bind verifies each actual InternalCall. In particular ImpulseScale
    // became ForceScale in .5; the compatibility property remains managed IL.
    for suffix in [
        "Options",
        "FillOptions",
        "ContactType",
        "Filter",
        "Target",
        "Order",
        "AtTransform",
        "Thickness",
        "FillAlpha",
        "PointScale",
        "NormalScale",
        "ImpulseScale",
        "ForceScale",
        "Colors",
    ] {
        let field = format!("m_Draw{suffix}");
        let key = field.clone();
        let colors = suffix == "Colors";
        api.bind(
            vm,
            e,
            &format!("PhysicsWorld_GetDraw{suffix}_Injected"),
            if colors { 2 } else { 1 },
            move |e, vm, a| {
                let id = world_id(vm, &a[0])?;
                let value = if api.initialize_draw(e, vm, id)? {
                    store(e)?.dynamics.world(id)?.draw.get(&key)?
                } else {
                    // Invalid handles return the individual getter defaults,
                    // not project overrides. 6000.7: 14d602b, 14d688b.
                    match suffix {
                        "Options" if e.since(6000, 7) => Value::I32(0x10a0),
                        "ContactType" if e.since(6000, 7) => Value::I32(1),
                        _ => {
                            let defaults = settings::world_definition(api, e, vm, false)?;
                            member(vm, &defaults, &key)?
                        }
                    }
                };
                if colors {
                    put(vm, &a[1], value)?;
                    Ok(None)
                } else {
                    Ok(Some(value))
                }
            },
        );
        api.bind(
            vm,
            e,
            &format!("PhysicsWorld_SetDraw{suffix}_Injected"),
            2,
            move |e, vm, a| {
                let id = world_id(vm, &a[0])?;
                if api.initialize_draw(e, vm, id)? {
                    let value = deref(vm, &a[1])?;
                    store(e)?
                        .dynamics
                        .world(id)?
                        .draw
                        .update(Draw(vec![(field.clone(), value)]))?;
                }
                Ok(None)
            },
        );
    }
}

#[test]
#[ignore = "requires original UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION 6000.3–7"]
fn original_physics_world_draw_state() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use crysirror_dotnet::clr::value::ManagedByRef;
    use std::{env, fs, path::PathBuf};

    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "UnityEngine.SharedInternalsModule.dll",
        "UnityEngine.ScriptingModule.dll",
        "UnityEngine.ManagedKernelModule.dll",
        "Unity.Scripting.dll",
        "UnityEngine.CoreModule.dll",
        "UnityEngine.BurstModule.dll",
        "UnityEngine.Physics2DModule.dll",
        "UnityEngine.PhysicsCore2DModule.dll",
    ] {
        let p = dir.join(name);
        if p.exists() {
            vm.load_assembly(&fs::read(p)?)?;
        }
    }
    let e = session::empty_engine_for_target(
        &env::var("UNITY_FRAMEWORK_VERSION")?,
        [360, 240],
        Some(24),
    );
    crate::burst::install(&mut vm);
    bind::install(&mut vm, &e);
    let name = if e.since(6000, 5) {
        "Unity.U2D.Physics.PhysicsWorld"
    } else {
        "UnityEngine.LowLevelPhysics2D.PhysicsWorld"
    };
    let ty = e.managed_type(&vm, name)?;
    let world = |vm: &mut Runtime, id: u32| -> R<_> {
        let h = vm.native_value_from_image(&ty, &id.to_le_bytes())?;
        let obj = vm.box_value(h, &ty)?.as_object()?;
        Ok((Value::ByRef(ManagedByRef::Boxed(obj)), vm.root(obj)?))
    };
    let (w, _root) = world(&mut vm, DEFAULT_WORLD)?;
    let (invalid, _invalid) = world(&mut vm, 0)?;
    let get = |vm: &mut Runtime, h: &Value, prop: &str| -> R<Value> {
        let m = vm.find_method(ty.assembly, name, &format!("get_{prop}"), 0)?;
        vm.invoke(m, std::slice::from_ref(h))?
            .ok_or_else(|| host(format!("{prop} returned void")))
    };
    let set = |vm: &mut Runtime, h: &Value, prop: &str, v: Value| -> R<()> {
        let m = vm.find_method(ty.assembly, name, &format!("set_{prop}"), 1)?;
        vm.invoke(m, &[h.clone(), v])?;
        Ok(())
    };
    let original = get(&mut vm, &w, "definition")?;
    let scale = if e.since(6000, 5) {
        "ForceScale"
    } else {
        "ImpulseScale"
    };
    for (suffix, min, valid, max) in [
        ("Thickness", 1., 4., 10.),
        ("FillAlpha", 0., 0.75, 1.),
        ("PointScale", 0.0001, 0.125, 10.),
        ("NormalScale", 0.0001, 2., 10.),
        (scale, 0.0001, 0.75, 10.),
    ] {
        let prop = format!("draw{suffix}");
        for v in [min, max, valid] {
            set(&mut vm, &w, &prop, Value::F32(v))?;
            assert_eq!(f32_arg(&get(&mut vm, &w, &prop)?)?, v, "{prop}");
        }
        for bad in [min - 1., max + 1., f32::NAN] {
            set(&mut vm, &w, &prop, Value::F32(bad))?;
            assert_eq!(
                f32_arg(&get(&mut vm, &w, &prop)?)?,
                valid,
                "rejected {prop}"
            );
        }
        let snapshot = get(&mut vm, &w, "definition")?;
        assert_eq!(
            f32_arg(&member(&vm, &snapshot, &format!("m_Draw{suffix}"))?)?,
            valid
        );
    }
    let mut flags = vec![("Options", 129), ("FillOptions", 3), ("ContactType", 2)];
    if e.since(6000, 5) {
        flags.push(("Filter", 4));
    }
    if e.since(6000, 6) {
        flags.extend([("Target", 2), ("Order", -47)]);
    }
    if e.since(6000, 7) {
        flags.push(("AtTransform", 1));
    }
    for (suffix, v) in flags {
        let prop = format!("draw{suffix}");
        set(&mut vm, &w, &prop, Value::I32(v))?;
        if suffix == "Target" {
            for invalid_target in [-1, 3] {
                set(&mut vm, &w, &prop, Value::I32(invalid_target))?;
            }
        }
        assert_eq!(get(&mut vm, &w, &prop)?.as_i32()?, v, "{prop}");
        let snapshot = get(&mut vm, &w, "definition")?;
        assert_eq!(
            member(&vm, &snapshot, &format!("m_Draw{suffix}"))?.as_i32()?,
            v
        );
    }
    let colors = get(&mut vm, &w, "drawColors")?;
    let palette = vm.runtime_type(&colors)?;
    let old = vm.native_value_image(&palette, &colors)?.to_vec();
    assert_eq!(old.len(), if e.since(6000, 7) { 48 * 16 } else { 45 * 16 });
    let mut bytes = old.clone();
    let n = bytes.len();
    bytes[..4].copy_from_slice(&0.25f32.to_le_bytes());
    bytes[n - 4..].copy_from_slice(&0.625f32.to_le_bytes());
    let colors = vm.native_value_from_image(&palette, &bytes)?;
    set(&mut vm, &w, "drawColors", colors)?;
    let snapshot = get(&mut vm, &w, "definition")?;
    let saved = member(&vm, &snapshot, "m_DrawColors")?;
    assert_eq!(vm.native_value_image(&palette, &saved)?.to_vec(), bytes);
    set(&mut vm, &invalid, "drawThickness", Value::F32(6.))?;
    assert_eq!(f32_arg(&get(&mut vm, &invalid, "drawThickness")?)?, 1.);
    assert_eq!(f32_arg(&get(&mut vm, &w, "drawThickness")?)?, 4.);
    if e.since(6000, 7) {
        assert_eq!(get(&mut vm, &invalid, "drawOptions")?.as_i32()?, 0x10a0);
        assert_eq!(get(&mut vm, &invalid, "drawContactType")?.as_i32()?, 1);
    }
    set(&mut vm, &w, "definition", original)?;
    let restored = get(&mut vm, &w, "drawColors")?;
    assert_eq!(vm.native_value_image(&palette, &restored)?.to_vec(), old);
    assert_eq!(f32_arg(&get(&mut vm, &w, "drawThickness")?)?, 1.);
    members(&mut vm, &e, &w)
}

#[cfg(test)]
fn members(vm: &mut Runtime, e: &Engine, world: &Value) -> anyhow::Result<()> {
    use crate::native::bind::{collections, extras::put_fields, managed_utf16};
    use crysirror_dotnet::clr::value::ManagedByRef;
    let api = store(e)?
        .dynamics
        .api
        .ok_or_else(|| host("2D module unavailable"))?;
    let asm = e.managed_type(vm, api.ty)?.assembly;
    let make = |vm: &mut Runtime, ty: &str, bytes: Option<&[u8]>| -> R<Value> {
        let ty = e.managed_type(vm, &api.name(ty))?;
        let value = match bytes {
            Some(b) => vm.native_value_from_image(&ty, b)?,
            None => vm.default_value(&ty)?,
        };
        Ok(Value::ByRef(ManagedByRef::Boxed(
            vm.box_value(value, &ty)?.as_object()?,
        )))
    };
    macro_rules! call {
        ($n:literal,$($a:expr),+) => {{
            let args=[$($a.clone()),+];
            vm.invoke_static(asm,api.ty,concat!($n,"_Injected"),&args)?
        }}
    }
    let def = make(vm, "PhysicsBodyDefinition", None)?;
    call!("PhysicsBody_GetDefaultDefinition", Value::I32(0), def);
    let a = make(vm, "PhysicsBody", None)?;
    let b = make(vm, "PhysicsBody", None)?;
    let world = (*world).clone();
    call!("PhysicsBody_Create", world, def, a);
    let p = e.layouts.new_vec2(vm, Vec2::X)?;
    put_fields(
        vm,
        &def,
        &[("m_Position", p), ("m_BodyType", Value::I32(0))],
    )?;
    call!("PhysicsBody_Create", world, def, b);
    if e.since(6000, 6) {
        let aabb = make(vm, "PhysicsAABB", None)?;
        let sd = make(vm, "PhysicsShapeDefinition", None)?;
        call!("PhysicsShape_GetDefaultDefinition", Value::I32(0), sd);
        let circle = make(vm, "CircleGeometry", None)?;
        put_fields(vm, &circle, &[("m_Radius", Value::F32(1.))])?;
        let live = make(vm, "PhysicsShape", None)?;
        let fixed = make(vm, "PhysicsShape", None)?;
        let check = |vm: &mut Runtime, lo: Vec2, hi: Vec2| -> R<()> {
            vm.invoke_static(
                asm,
                api.ty,
                "PhysicsWorld_GetBounds_Injected",
                &[world.clone(), aabb.clone()],
            )?;
            let lower = member(vm, &aabb, "m_LowerBound")?;
            let upper = member(vm, &aabb, "m_UpperBound")?;
            let actual = e.layouts.vec2(vm, &lower)?;
            assert!(
                actual.abs_diff_eq(lo, 1e-5),
                "world lower {actual:?} vs {lo:?}"
            );
            let actual = e.layouts.vec2(vm, &upper)?;
            assert!(
                actual.abs_diff_eq(hi, 1e-5),
                "world upper {actual:?} vs {hi:?}"
            );
            Ok(())
        };
        check(vm, Vec2::ZERO, Vec2::ZERO)?;
        call!("PhysicsShape_CreateCircleShape", a, circle, sd, fixed);
        check(vm, Vec2::splat(-1.04), Vec2::splat(1.04))?;
        call!("PhysicsShape_CreateCircleShape", b, circle, sd, live);
        check(vm, Vec2::new(-1.04, -1.07), Vec2::new(2.07, 1.07))?;
        let make_pos = |vm: &mut Runtime, e: &Engine, x: f32| -> R<Value> {
            let ty = e.managed_type(vm, "UnityEngine.Vector2")?;
            let v = e.layouts.new_vec2(vm, Vec2::new(x, 0.))?;
            Ok(Value::ByRef(ManagedByRef::Boxed(
                vm.box_value(v, &ty)?.as_object()?,
            )))
        };
        let pos = make_pos(vm, e, 1.02)?;
        call!("PhysicsBody_SetPosition", b, pos);
        check(vm, Vec2::new(-1.04, -1.07), Vec2::new(2.07, 1.07))?;
        let pos = make_pos(vm, e, 3.)?;
        call!("PhysicsBody_SetPosition", b, pos);
        check(vm, Vec2::new(-1.04, -1.07), Vec2::new(4.07, 1.07))?;
        call!("PhysicsBody_SetEnabled", b, Value::I32(0));
        check(vm, Vec2::splat(-1.04), Vec2::splat(1.04))?;
        call!("PhysicsBody_SetEnabled", b, Value::I32(1));
        check(vm, Vec2::new(-1.04, -1.07), Vec2::new(4.07, 1.07))?;
        call!("PhysicsShape_Destroy", fixed, Value::I32(1), Value::I32(0));
        call!("PhysicsShape_Destroy", live, Value::I32(1), Value::I32(0));
        check(vm, Vec2::ZERO, Vec2::ZERO)?;
    }
    let jd = make(vm, "PhysicsDistanceJointDefinition", None)?;
    call!("DistanceJoint_GetDefaultDefinition", Value::I32(0), jd);
    let av = deref(vm, &a)?;
    let bv = deref(vm, &b)?;
    put_fields(
        vm,
        &jd,
        &[
            ("m_BodyA", av),
            ("m_BodyB", bv),
            ("m_DrawScale", Value::F32(0.5)),
        ],
    )?;
    let distance = make(vm, "PhysicsDistanceJoint", None)?;
    call!("DistanceJoint_Create", world, jd, distance);
    let joint_id = body_id(vm, &distance)?.to_le_bytes();
    let joint = make(vm, "PhysicsJoint", Some(&joint_id))?;
    assert_eq!(
        call!("PhysicsJoint_GetDrawScale", joint),
        Some(Value::F32(0.5))
    );
    for v in [0.0001, 10., 2.5, 0., 11., f32::NAN] {
        call!("PhysicsJoint_SetDrawScale", joint, Value::F32(v));
        if v > 0. && v <= 10. {
            assert_eq!(
                call!("PhysicsJoint_GetDrawScale", joint),
                Some(Value::F32(v))
            );
        }
    }
    assert_eq!(
        call!("PhysicsJoint_GetDrawScale", joint),
        Some(Value::F32(2.5))
    );
    if e.since(6000, 5) {
        call!("PhysicsJoint_SetWorldDrawing", joint, Value::I32(0));
        assert_eq!(
            call!("PhysicsJoint_GetWorldDrawing", joint),
            Some(Value::I32(0))
        );
        call!("DistanceJoint_ReadDefinition", distance, jd);
        assert_eq!(member(vm, &jd, "m_DrawScale")?.as_f32()?, 2.5);
        assert!(!bool_arg(&member(vm, &jd, "m_WorldDrawing")?)?);
        call!("PhysicsBody_SetWorldDrawing", a, Value::I32(0));
        assert_eq!(call!("PhysicsBody_GetWorldDrawing", a), Some(Value::I32(0)));
        assert_eq!(call!("PhysicsBody_GetWorldDrawing", b), Some(Value::I32(1)));
        call!("PhysicsBody_ReadDefinition", a, def);
        assert!(!bool_arg(&member(vm, &def, "m_WorldDrawing")?)?);

        let chain = make(vm, "PhysicsChain", None)?;
        let cd = make(vm, "PhysicsChainDefinition", None)?;
        call!("PhysicsChain_GetDefaultDefinition", Value::I32(0), cd);
        let m = vm.find_method(asm, api.ty, "PhysicsChain_Create_Injected", 4)?;
        let param = vm.assembly(asm)?.method(m.token)?.signature.params[1].clone();
        let (_, wrapper) =
            managed_utf16::parameter(vm, asm, &param).ok_or_else(|| host("chain span metadata"))?;
        let initial = vm.default_value(&wrapper)?;
        let span = Value::ByRef(ManagedByRef::Boxed(
            vm.box_value(initial, &wrapper)?.as_object()?,
        ));
        let pts = vm.allocate_domain_storage(32, 8)?;
        let data: Vec<u8> = [0f32, 0., 2., 0., 2., 2., 0., 2.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        vm.write_native(pts, &data)?;
        put_fields(
            vm,
            &span,
            &[
                ("begin", Value::NativeInt(pts as isize)),
                ("length", Value::I32(4)),
            ],
        )?;
        call!("PhysicsChain_Create", a, span, cd, chain);
        vm.release_domain_storage(pts)?;
        let bt = e.managed_type(vm, &format!("{}+PhysicsBuffer", api.ty))?;
        let empty = vm.default_value(&bt)?;
        let buf = Value::ByRef(ManagedByRef::Boxed(vm.box_value(empty, &bt)?.as_object()?));
        call!("PhysicsChain_GetSegments", chain, Value::I32(3), buf);
        assert_eq!(member(vm, &buf, "m_Size")?.as_i32()?, 4);
        let addr = member(vm, &buf, "m_Buffer")?.as_native_int()? as usize;
        let ids = vm.read_native(addr, 32)?;
        collections::release_temp_job(e, vm, addr)?;
        let sd = make(vm, "PhysicsShapeDefinition", None)?;
        call!("PhysicsChain_SetWorldDrawing", chain, Value::I32(0));
        for id in ids.chunks_exact(8) {
            let edge = make(vm, "PhysicsShape", Some(id))?;
            assert_eq!(
                call!("PhysicsShape_GetWorldDrawing", edge),
                Some(Value::I32(0))
            );
            call!("PhysicsShape_ReadDefinition", edge, sd);
            assert!(!bool_arg(&member(vm, &sd, "m_WorldDrawing")?)?);
        }
        let edge = make(vm, "PhysicsShape", Some(&ids[..8]))?;
        if e.since(6000, 7) {
            let wd = make(vm, "PhysicsWorldDefinition", None)?;
            call!("PhysicsWorld_ReadDefinition", world, wd);
            let other = make(vm, "PhysicsWorld", None)?;
            call!("PhysicsWorld_Create", wd, other);
            let remote = make(vm, "PhysicsBody", None)?;
            call!("PhysicsBody_Create", other, def, remote);
            let batch = vm.allocate_domain_storage(32, 8)?;
            put_fields(vm, &span, &[("begin", Value::NativeInt(batch as isize))])?;
            let local = body_id(vm, &a)?;
            let far = body_id(vm, &remote)?;
            assert_ne!(local, far);
            for (kind, item) in [("Body", &a), ("Joint", &joint), ("Shape", &edge)] {
                let id = body_id(vm, item)?;
                let list = if kind == "Body" {
                    [id, 0, id, far]
                } else {
                    [id, 0, id, 0]
                };
                let bytes: Vec<u8> = list.into_iter().flat_map(u64::to_le_bytes).collect();
                vm.write_native(batch, &bytes)?;
                let op = format!("Physics{kind}_SetSelectedDrawing_Injected");
                let rejected =
                    vm.invoke_static(asm, api.ty, &op, &[span.clone(), Value::I32(1)])?;
                assert_eq!(
                    rejected,
                    Some(Value::I32(if kind == "Body" { 1 } else { 2 }))
                );
            }
            vm.release_domain_storage(batch)?;
            for flag in [1, 0] {
                assert_eq!(
                    call!("PhysicsBody_GetSelectedDrawing", a),
                    Some(Value::I32(flag))
                );
                assert_eq!(
                    call!("PhysicsJoint_GetSelectedDrawing", joint),
                    Some(Value::I32(flag))
                );
                assert_eq!(
                    call!("PhysicsShape_GetSelectedDrawing", edge),
                    Some(Value::I32(flag))
                );
                assert_eq!(
                    call!("PhysicsBody_GetSelectedDrawing", remote),
                    Some(Value::I32(1))
                );
                call!("PhysicsWorld_ClearDrawSelected", world);
            }
            call!("PhysicsWorld_Destroy", other, Value::I32(0));
            assert_eq!(
                call!("PhysicsBody_GetSelectedDrawing", remote),
                Some(Value::I32(0))
            );
        }
        call!("PhysicsShape_SetWorldDrawing", edge, Value::I32(1));
        assert_eq!(
            call!("PhysicsShape_GetWorldDrawing", edge),
            Some(Value::I32(1))
        );
        assert_eq!(
            call!("PhysicsChain_GetWorldDrawing", chain),
            Some(Value::I32(0))
        );
        call!("PhysicsChain_SetWorldDrawing", chain, Value::I32(0));
        assert_eq!(
            call!("PhysicsShape_GetWorldDrawing", edge),
            Some(Value::I32(0))
        );
        assert_eq!(
            call!("PhysicsChain_Destroy", chain, Value::I32(0)),
            Some(Value::I32(1))
        );
        assert_eq!(
            call!("PhysicsShape_GetWorldDrawing", edge),
            Some(Value::I32(0))
        );
    }
    if e.since(6000, 7) {
        for target in [2, -1, 3] {
            call!("PhysicsBody_SetDrawTarget", b, Value::I32(target));
        }
        for depth in [-0.5, f32::INFINITY] {
            call!("PhysicsBody_SetDrawDepth", b, Value::F32(depth));
        }
        assert_eq!(call!("PhysicsBody_GetDrawTarget", b), Some(Value::I32(2)));
        assert_eq!(call!("PhysicsBody_GetDrawDepth", b), Some(Value::F32(-0.5)));
        call!("PhysicsBody_ReadDefinition", b, def);
        assert_eq!(member(vm, &def, "m_DrawTarget")?.as_i32()?, 2);
        assert_eq!(member(vm, &def, "m_DrawDepth")?.as_f32()?, -0.5);
    }
    assert_eq!(
        call!("PhysicsBody_Destroy", b, Value::I32(0)),
        Some(Value::I32(1))
    );
    assert_eq!(
        call!("PhysicsJoint_GetDrawScale", joint),
        Some(Value::F32(0.))
    );
    Ok(())
}
