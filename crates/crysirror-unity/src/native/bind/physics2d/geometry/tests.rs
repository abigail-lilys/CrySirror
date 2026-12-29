// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, math::deref, session};
use anyhow::{Context, Result};
use crysirror_dotnet::clr::value::ManagedByRef;
use std::{fs, path::PathBuf};

fn byref(vm: &mut Runtime, value: Value) -> Result<Value> {
    let ty = match &value {
        Value::Struct(s) => s.ty.clone(),
        Value::F32(_) => vm.builtin("System.Single"),
        _ => anyhow::bail!("expected vector, struct or scalar"),
    };
    let id = vm.box_value(value, &ty)?.as_object()?;
    Ok(Value::ByRef(ManagedByRef::Boxed(id)))
}

#[test]
fn slabs_limit_and_origin() {
    let hit = |p, v, h| cast(Vec2::ZERO, Vec2::splat(4.), p, v, h);
    assert_eq!(hit(Vec2::ONE, Vec2::X, 1.), None);
    assert_eq!(hit(Vec2::NEG_X, Vec2::Y, 1.), None);
    assert_eq!(hit(Vec2::NEG_Y, Vec2::Y, 0.99), None);
    assert_eq!(
        hit(Vec2::NEG_Y, Vec2::Y, 1.),
        Some((Vec2::NEG_Y, Vec2::ZERO, 1.))
    );
    assert_eq!(hit(Vec2::Y, Vec2::X, 1.), Some((Vec2::NEG_X, Vec2::Y, 0.)));
    assert_eq!(
        hit(Vec2::new(5., 2.), Vec2::NEG_X, 1.),
        Some((Vec2::X, Vec2::new(4., 2.), 1.))
    );
}

#[test]
#[ignore = "requires original Unity 6000.3+ Linux Mono managed modules"]
fn original_geometry_api() -> Result<()> {
    let dir = PathBuf::from(std::env::var_os("UNITY_FRAMEWORK_DIR").context("framework path")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "UnityEngine.ManagedKernelModule.dll",
        "UnityEngine.ScriptingModule.dll",
        "UnityEngine.CoreModule.dll",
    ] {
        let path = dir.join(name);
        if path.is_file() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let (module, api, ty) = if dir.join("UnityEngine.PhysicsCore2DModule.dll").is_file() {
        (
            "PhysicsCore2D",
            Api("Unity.U2D.Physics"),
            "Unity.U2D.Physics.Scripting2D",
        )
    } else {
        (
            "Physics2D",
            Api("UnityEngine.LowLevelPhysics2D"),
            "UnityEngine.LowLevelPhysics2D.PhysicsLowLevelScripting2D",
        )
    };
    let asm = vm.load_assembly(&fs::read(
        dir.join(format!("UnityEngine.{module}Module.dll")),
    )?)?;
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let mut exercised = std::collections::BTreeSet::new();
    macro_rules! call{
        ($method:expr,$($a:expr),* )=>{{
            let args=[$($a.clone()),*];
            let m=vm.find_method(asm,ty,$method,args.len())?;
            let token=m.token;
            let value=vm.invoke(m,&args).with_context(||format!("{} {}",version,$method))?;
            exercised.insert(token);
            value
        }}
    }
    macro_rules! scalar{
        ($expected:expr,$method:expr,$($a:expr),*)=>{{
            let actual=call!($method,$($a),*).context("scalar")?.as_f32()?;
            assert!((actual-$expected).abs()<0.00001,"{}: {}",$method,actual);
        }}
    }
    macro_rules! vector {
        ($v:expr,$expected:expr) => {{
            let actual = $v;
            assert!(
                actual.abs_diff_eq($expected, 1e-5),
                "{actual:?} != {:?}",
                $expected
            );
        }};
    }
    use Value::F32;
    let math = format!("{}.PhysicsMath", api.0);
    let radians = vm.find_method(asm, &math, "ToRadians", 1)?;
    assert_eq!(vm.invoke(radians, &[F32(180.)])?, Some(F32(PI)));
    scalar!(PI, "PhysicsMath_PI",);
    scalar!(TAU, "PhysicsMath_TAU",);
    scalar!(57.29578, "PhysicsMath_ToDegrees", F32(1.));
    scalar!(PI / 2., "PhysicsMath_Atan2", F32(1.), F32(0.));
    scalar!(
        -1.2065248,
        "PhysicsMath_SpringDamper",
        F32(2.),
        F32(0.3),
        F32(4.),
        F32(5.),
        F32(0.01)
    );
    let c = byref(&mut vm, F32(0.))?;
    let s = byref(&mut vm, F32(0.))?;
    call!("PhysicsMath_CosSin", F32(1.), c, s);
    vector!(
        Vec2::new(deref(&vm, &c)?.as_f32()?, deref(&vm, &s)?.as_f32()?),
        Vec2::new(0.5403023, 0.8414709)
    );
    let x = api.rotation(&e, &mut vm, Vec2::X)?;
    let y = api.rotation(&e, &mut vm, Vec2::Y)?;
    let rx = byref(&mut vm, x.clone())?;
    let ry = byref(&mut vm, y.clone())?;
    let out = byref(&mut vm, x.clone())?;
    let v = e.layouts.new_vec2(&mut vm, Vec2::new(3., 4.))?;
    let point = byref(&mut vm, v.clone())?;
    let tmp = byref(&mut vm, v.clone())?;
    let create = vm.find_method(asm, ty, "PhysicsRotate_CreateAngle", 1)?;
    let rot = vm.invoke(create, &[F32(1.)])?.context("CreateAngle")?;
    vector!(
        direction(&e, &mut vm, &rot)?,
        Vec2::new(0.5403023, 0.8414709)
    );
    scalar!(0.7168145, "PhysicsRotate_UnwindAngle", F32(7.));
    assert_eq!(
        call!("PhysicsRotate_IsValid_Injected", rx),
        Some(Value::I32(1))
    );
    assert_eq!(
        call!("PhysicsRotate_IsNormalized_Injected", ry),
        Some(Value::I32(1))
    );
    scalar!(PI / 2., "PhysicsRotate_GetAngle_Injected", ry);
    scalar!(PI / 2., "PhysicsRotate_GetRelativeAngle_Injected", rx, ry);
    scalar!(
        4.,
        "PhysicsRotate_AngularVelocity_Injected",
        rx,
        ry,
        F32(0.25)
    );
    call!("PhysicsRotate_Normalize_Injected", point, out);
    vector!(direction(&e, &mut vm, &out)?, Vec2::new(0.6, 0.8));
    call!("PhysicsRotate_IntegrateRotation_Injected", rx, F32(1.), out);
    vector!(direction(&e, &mut vm, &out)?, Vec2::splat(0.70710677));
    call!(
        "PhysicsRotate_LerpRotation_Injected",
        rx,
        ry,
        F32(0.25),
        out
    );
    vector!(
        direction(&e, &mut vm, &out)?,
        Vec2::new(0.94868326, 0.31622776)
    );
    call!("PhysicsRotate_Rotate_Injected", rx, F32(1.), out);
    vector!(
        direction(&e, &mut vm, &out)?,
        Vec2::new(0.5403023, 0.8414709)
    );
    for (method, expected) in [
        ("MultiplyRotation", Vec2::Y),
        ("InverseMultiplyRotation", Vec2::NEG_Y),
    ] {
        call!(&format!("PhysicsRotate_{method}_Injected"), ry, rx, out);
        vector!(direction(&e, &mut vm, &out)?, expected);
    }
    for (method, expected) in [
        ("RotateVector", Vec2::new(-4., 3.)),
        ("InverseRotateVector", Vec2::new(4., -3.)),
    ] {
        call!(&format!("PhysicsRotate_{method}_Injected"), ry, point, tmp);
        vector!(e.layouts.vec2(&mut vm, &tmp)?, expected);
    }
    let normal = e.layouts.new_vec2(&mut vm, Vec2::X)?;
    let plane = api.object(
        &e,
        &mut vm,
        "PhysicsPlane",
        &[("normal", normal), ("offset", F32(7.))],
    )?;
    let plane = byref(&mut vm, plane)?;
    assert_eq!(
        call!("PhysicsPlane_IsValid_Injected", plane),
        Some(Value::I32(1))
    );
    scalar!(-4., "PhysicsPlane_GetSeparation_Injected", plane, point);
    let t = api.object(
        &e,
        &mut vm,
        "PhysicsTransform",
        &[("position", v), ("rotation", y)],
    )?;
    let tr = byref(&mut vm, t.clone())?;
    let result = byref(&mut vm, t)?;
    assert_eq!(
        call!("PhysicsTransform_IsValid_Injected", tr),
        Some(Value::I32(1))
    );
    for (prefix, pos, dir) in [
        ("", Vec2::new(-1., 7.), Vec2::NEG_X),
        ("Inverse", Vec2::ZERO, Vec2::X),
    ] {
        call!(
            &format!("PhysicsTransform_{prefix}TransformPoint_Injected"),
            tr,
            point,
            tmp
        );
        vector!(e.layouts.vec2(&mut vm, &tmp)?, pos);
        call!(
            &format!("PhysicsTransform_{prefix}MultiplyTransform_Injected"),
            tr,
            tr,
            result
        );
        vector!(vec_field(&e, &mut vm, &result, "position")?, pos);
        let q = member(&vm, &result, "rotation")?;
        vector!(direction(&e, &mut vm, &q)?, dir);
    }
    let mut make_box = |lo, hi| -> Result<Value> {
        let l = e.layouts.new_vec2(&mut vm, lo)?;
        let h = e.layouts.new_vec2(&mut vm, hi)?;
        let v = api.object(
            &e,
            &mut vm,
            "PhysicsAABB",
            &[("m_LowerBound", l), ("m_UpperBound", h)],
        )?;
        byref(&mut vm, v)
    };
    let b = make_box(Vec2::ZERO, Vec2::splat(4.))?;
    let b2 = make_box(Vec2::ONE, Vec2::splat(5.))?;
    let union = make_box(Vec2::ONE, Vec2::ZERO)?;
    assert_eq!(
        call!("PhysicsAABB_IsValid_Injected", union),
        Some(Value::I32(0))
    );
    scalar!(16., "PhysicsAABB_Perimeter_Injected", b);
    assert_eq!(
        call!("PhysicsAABB_OverlapPoint_Injected", b, point),
        Some(Value::I32(1))
    );
    assert_eq!(
        call!("PhysicsAABB_Overlap_Injected", b, b2),
        Some(Value::I32(1))
    );
    assert_eq!(
        call!("PhysicsAABB_Contains_Injected", b, b2),
        Some(Value::I32(0))
    );
    call!("PhysicsAABB_Union_Injected", b, b2, union);
    assert_eq!(bounds(&e, &mut vm, &union)?, (Vec2::ZERO, Vec2::splat(5.)));
    call!("PhysicsAABB_Center_Injected", b2, tmp);
    vector!(e.layouts.vec2(&mut vm, &tmp)?, Vec2::splat(3.));
    call!("PhysicsAABB_Extents_Injected", b2, tmp);
    vector!(e.layouts.vec2(&mut vm, &tmp)?, Vec2::splat(2.));
    let origin = e.layouts.new_vec2(&mut vm, Vec2::new(-1., 2.))?;
    let delta = e.layouts.new_vec2(&mut vm, Vec2::new(6., 0.))?;
    let cast_vertices = api.object(
        &e,
        &mut vm,
        "PhysicsShape+ShapeArray",
        &[("m_Vertex0", origin.clone())],
    )?;
    let proxy = api.object(
        &e,
        &mut vm,
        "PhysicsShape+ShapeProxy",
        &[
            ("m_Vertices", cast_vertices),
            ("m_Count", Value::I32(1)),
            ("m_Radius", F32(0.5)),
        ],
    )?;
    let motion = api.object(
        &e,
        &mut vm,
        "PhysicsQuery+CastShapeInput",
        &[
            ("m_ShapeProxy", proxy.clone()),
            ("m_Translation", delta.clone()),
            ("m_MaxFraction", F32(1.)),
            ("m_CanEncroach", Value::I32(0)),
        ],
    )?;
    let motion = byref(&mut vm, motion)?;
    let ray = api.object(
        &e,
        &mut vm,
        "PhysicsQuery+CastRayInput",
        &[
            ("m_Origin", origin),
            ("m_Translation", delta),
            ("m_MaxFraction", F32(1.)),
        ],
    )?;
    let ray = byref(&mut vm, ray)?;
    let hit = api.object(&e, &mut vm, "PhysicsQuery+CastResult", &[])?;
    let hit = byref(&mut vm, hit)?;
    call!("PhysicsAABB_CastRay_Injected", b, ray, hit);
    assert_eq!(
        member(
            &vm,
            &hit,
            if module == "Physics2D" {
                "m_Hit"
            } else {
                "m_IsValid"
            }
        )?
        .as_i32()?,
        1
    );
    vector!(vec_field(&e, &mut vm, &hit, "m_Normal")?, Vec2::NEG_X);
    vector!(vec_field(&e, &mut vm, &hit, "m_Point")?, Vec2::new(0., 2.));
    assert!((member(&vm, &hit, "m_Fraction")?.as_f32()? - 1. / 6.).abs() < 1e-6);
    let p = e.layouts.new_vec2(&mut vm, Vec2::new(2., 2.))?;
    let q = e.layouts.new_vec2(&mut vm, Vec2::new(2., 4.))?;
    let ghosts = e.layouts.new_vec2(&mut vm, Vec2::ZERO)?;
    let disk = api.object(
        &e,
        &mut vm,
        "CircleGeometry",
        &[("m_Center", p.clone()), ("m_Radius", F32(1.))],
    )?;
    let capsule = api.object(
        &e,
        &mut vm,
        "CapsuleGeometry",
        &[
            ("m_Center1", p.clone()),
            ("m_Center2", q.clone()),
            ("m_Radius", F32(1.)),
        ],
    )?;
    let line = api.object(
        &e,
        &mut vm,
        "SegmentGeometry",
        &[("m_Point1", p), ("m_Point2", q)],
    )?;
    let chain = api.object(
        &e,
        &mut vm,
        "ChainSegmentGeometry",
        &[
            ("m_Segment", line.clone()),
            ("m_Ghost1", ghosts.clone()),
            ("m_Ghost2", ghosts),
        ],
    )?;
    let mass = api.object(&e, &mut vm, "PhysicsBody+MassConfiguration", &[])?;
    let mass = byref(&mut vm, mass)?;
    let ok = if module == "Physics2D" {
        "m_Hit"
    } else {
        "m_IsValid"
    };
    let ta = deref(&vm, &tr)?;
    let pb = e.layouts.new_vec2(&mut vm, Vec2::new(3., 7.))?;
    let rb = member(&vm, &ta, "rotation")?;
    let tb = api.object(
        &e,
        &mut vm,
        "PhysicsTransform",
        &[("position", pb), ("rotation", rb)],
    )?;
    let other_tr = byref(&mut vm, tb.clone())?;
    let ab = byref(&mut vm, line.clone())?;
    let distances = api.object(&e, &mut vm, "PhysicsQuery+SegmentDistanceResult", &[])?;
    let distances = byref(&mut vm, distances)?;
    call!(
        "PhysicsQuery_SegmentDistance_Injected",
        ab,
        tr,
        ab,
        other_tr,
        distances
    );
    vector!(
        vec_field(&e, &mut vm, &distances, "m_Closest1")?,
        Vec2::new(1., 6.)
    );
    vector!(
        vec_field(&e, &mut vm, &distances, "m_Closest2")?,
        Vec2::new(1., 9.)
    );
    assert_eq!(member(&vm, &distances, "m_Fraction1")?.as_f32()?, 0.);
    assert_eq!(member(&vm, &distances, "m_Fraction2")?.as_f32()?, 0.);
    let (distance_key, expected) = if e.since(6000, 7) {
        ("m_SqrDistance", 9.)
    } else {
        ("m_Distance", 3.)
    };
    assert_eq!(member(&vm, &distances, distance_key)?.as_f32()?, expected);
    let mut fields = vec![
        ("m_ShapeProxyA", proxy.clone()),
        ("m_ShapeProxyB", proxy),
        ("m_TransformA", ta),
        ("m_TransformB", tb),
    ];
    for radii in [0, 1] {
        fields.push(("m_UseRadii", Value::I32(radii)));
        let input = api.object(&e, &mut vm, "PhysicsQuery+DistanceInput", &fields)?;
        let query = byref(&mut vm, input)?;
        let r = api.object(&e, &mut vm, "PhysicsQuery+DistanceResult", &[])?;
        let r = byref(&mut vm, r)?;
        call!("PhysicsQuery_ShapeDistance_Injected", query, r);
        let radius = radii as f32 * 0.5;
        assert_eq!(member(&vm, &r, "m_Distance")?.as_f32()?, 3. - 2. * radius);
        vector!(
            vec_field(&e, &mut vm, &r, "m_PointA")?,
            Vec2::new(1., 3. + radius)
        );
        vector!(
            vec_field(&e, &mut vm, &r, "m_PointB")?,
            Vec2::new(1., 6. - radius)
        );
        vector!(vec_field(&e, &mut vm, &r, "m_Normal")?, Vec2::Y);
        assert_eq!(member(&vm, &r, "m_Iterations")?.as_i32()?, 1);
        assert_eq!(member(&vm, &r, "m_SimplexCount")?.as_i32()?, 0);
        fields.pop();
    }
    fields.extend([
        (
            "m_TranslationB",
            e.layouts.new_vec2(&mut vm, Vec2::NEG_Y * 6.)?,
        ),
        ("m_MaxFraction", F32(1.)),
        ("m_CanEncroach", Value::I32(0)),
    ]);
    let input = api.object(&e, &mut vm, "PhysicsQuery+CastShapePairInput", &fields)?;
    let query = byref(&mut vm, input)?;
    call!("PhysicsQuery_CastShapes_Injected", query, hit);
    assert_eq!(member(&vm, &hit, ok)?.as_i32()?, 1);
    assert_eq!(member(&vm, &hit, "m_Iterations")?.as_i32()?, 2);
    vector!(vec_field(&e, &mut vm, &hit, "m_Normal")?, Vec2::Y);
    vector!(vec_field(&e, &mut vm, &hit, "m_Point")?, Vec2::new(1., 3.5));
    assert!((member(&vm, &hit, "m_Fraction")?.as_f32()? - 2.005 / 6.).abs() < 1e-5);
    for (kind, shape, lo, hi) in [
        ("Circle", disk, Vec2::new(0., 5.), Vec2::new(2., 7.)),
        ("Capsule", capsule, Vec2::new(-2., 5.), Vec2::new(2., 7.)),
        ("Segment", line, Vec2::new(-1., 6.), Vec2::new(1., 6.)),
        ("ChainSegment", chain, Vec2::new(-1., 6.), Vec2::new(1., 6.)),
    ] {
        let shape = byref(&mut vm, shape)?;
        let name = |op: &str| format!("{kind}Geometry_{op}_Injected");
        assert_eq!(call!(&name("IsValid"), shape), Some(Value::I32(1)));
        call!(&name("CalculateAABB"), shape, tr, union);
        assert_eq!(bounds(&e, &mut vm, &union)?, (lo, hi));
        call!(&name("ClosestPoint"), shape, point, tmp);
        if kind == "Circle" {
            vector!(
                e.layouts.vec2(&mut vm, &tmp)?,
                Vec2::splat(2.) + Vec2::new(1., 2.).normalize()
            );
        } else {
            let x = if kind == "Capsule" { 3. } else { 2. };
            vector!(e.layouts.vec2(&mut vm, &tmp)?, Vec2::new(x, 4.));
        }
        let round = matches!(kind, "Circle" | "Capsule");
        call!(&name("CastShape"), shape, motion, hit);
        assert_eq!(member(&vm, &hit, ok)?.as_i32()?, 1);
        assert_eq!(member(&vm, &hit, "m_Iterations")?.as_i32()?, 2);
        vector!(vec_field(&e, &mut vm, &hit, "m_Normal")?, Vec2::NEG_X);
        let x = if round { 1. } else { 2. };
        vector!(vec_field(&e, &mut vm, &hit, "m_Point")?, Vec2::new(x, 2.));
        assert!((member(&vm, &hit, "m_Fraction")?.as_f32()? - (x + 0.505) / 6.).abs() < 1e-5);
        if round {
            assert_eq!(
                call!(&name("OverlapPoint"), shape, point),
                Some(Value::I32((kind == "Capsule") as i32))
            );
            call!(&name("CalculateMassConfiguration"), shape, F32(2.), mass);
            let m = member(&vm, &mass, "m_Mass")?.as_f32()?;
            let j = member(&vm, &mass, "m_RotationalInertia")?.as_f32()?;
            if kind == "Circle" {
                assert!((m - TAU).abs() < 1e-5 && (j - PI).abs() < 1e-5);
            } else {
                assert!((m - 8. - TAU).abs() < 1e-5);
                call!(&name("Validate"), shape, shape);
            }
            call!(&name("CastRay"), shape, ray, hit);
        } else {
            call!(&name("CastRay"), shape, ray, Value::I32(1), hit);
            assert_eq!(member(&vm, &hit, ok)?.as_i32()?, 0);
            call!(&name("CastRay"), shape, ray, Value::I32(0), hit);
        }
        assert_eq!(member(&vm, &hit, ok)?.as_i32()?, 1);
        vector!(vec_field(&e, &mut vm, &hit, "m_Normal")?, Vec2::NEG_X);
        vector!(
            vec_field(&e, &mut vm, &hit, "m_Point")?,
            Vec2::new(if round { 1. } else { 2. }, 2.)
        );
        let t = member(&vm, &hit, "m_Fraction")?.as_f32()?;
        assert!((t - if round { 1. / 3. } else { 0.5 }).abs() < 1e-6);
    }
    // The chain crosses the ray twice, in reverse order of distance.
    // Rejecting the back side drops the nearer crossing only.
    let chain_buf = vm.allocate_domain_storage(32, 8)?;
    let chain = api.object(
        &e,
        &mut vm,
        "ChainGeometry",
        &[
            ("m_Points", Value::NativeInt(chain_buf as isize)),
            ("m_Count", Value::I32(4)),
        ],
    )?;
    let chain = byref(&mut vm, chain)?;
    let mut data = Vec::new();
    for x in [4f32, 3., 4., 1., 2., 1., 2., 3.] {
        data.extend(x.to_le_bytes());
    }
    vm.write_native(chain_buf, &data)?;
    assert_eq!(
        call!("ChainGeometry_IsValid_Injected", chain),
        Some(Value::I32(1))
    );
    call!("ChainGeometry_CalculateAABB_Injected", chain, tr, union);
    assert_eq!(
        bounds(&e, &mut vm, &union)?,
        (Vec2::new(0., 6.), Vec2::new(2., 8.))
    );
    call!("ChainGeometry_ClosestPoint_Injected", chain, point, tmp);
    vector!(e.layouts.vec2(&mut vm, &tmp)?, Vec2::new(4., 3.));
    for (sided, x) in [(0, 2.), (1, 4.)] {
        call!(
            "ChainGeometry_CastRay_Injected",
            chain,
            ray,
            Value::I32(sided),
            hit
        );
        assert_eq!(member(&vm, &hit, ok)?.as_i32()?, 1);
        vector!(vec_field(&e, &mut vm, &hit, "m_Point")?, Vec2::new(x, 2.));
    }
    call!("ChainGeometry_CastShape_Injected", chain, motion, hit);
    vector!(vec_field(&e, &mut vm, &hit, "m_Point")?, Vec2::splat(2.));
    vm.write_native(chain_buf + 8, &data[..8])?;
    assert_eq!(
        call!("ChainGeometry_IsValid_Injected", chain),
        Some(Value::I32(0))
    );
    let poly = api.object(&e, &mut vm, "PolygonGeometry", &[])?;
    let Value::Struct(ref structure) = poly else {
        anyhow::bail!("polygon ABI");
    };
    let polygon_ty = structure.ty.clone();
    let poly = byref(&mut vm, poly)?;
    assert_eq!(
        call!("PolygonGeometry_IsValid_Injected", poly),
        Some(Value::I32(0))
    );
    let size = e.layouts.new_vec2(&mut vm, Vec2::new(4., 2.))?;
    let size = byref(&mut vm, size)?;
    call!(
        "PolygonGeometry_CreateBox_Injected",
        size,
        F32(0.),
        tr,
        Value::I32(0),
        poly
    );
    for (method, input, t, i) in [
        ("PolygonGeometry_CastShape_Injected", motion, 2.505 / 6., 2),
        ("PolygonGeometry_CastRay_Injected", ray, 0.5, 0),
    ] {
        call!(method, poly, input, hit);
        assert_eq!(member(&vm, &hit, ok)?.as_i32()?, 1);
        assert_eq!(member(&vm, &hit, "m_Iterations")?.as_i32()?, i);
        vector!(vec_field(&e, &mut vm, &hit, "m_Normal")?, Vec2::NEG_X);
        vector!(vec_field(&e, &mut vm, &hit, "m_Point")?, Vec2::splat(2.));
        assert!((member(&vm, &hit, "m_Fraction")?.as_f32()? - t).abs() < 1e-5);
    }
    let first = |vm: &mut Runtime, field| -> Result<Vec2> {
        let arr = member(vm, &poly, field)?;
        Ok(vec_field(&e, vm, &arr, "m_Vertex0")?)
    };
    assert_eq!(member(&vm, &poly, "m_Count")?.as_i32()?, 4);
    vector!(first(&mut vm, "vertices")?, Vec2::new(4., 2.));
    vector!(first(&mut vm, "normals")?, Vec2::X);
    vector!(
        vec_field(&e, &mut vm, &poly, "m_Centroid")?,
        Vec2::new(3., 4.)
    );
    assert_eq!(
        call!("PolygonGeometry_OverlapPoint_Injected", poly, point),
        Some(Value::I32(1))
    );
    call!(
        "PolygonGeometry_CalculateMassConfiguration_Injected",
        poly,
        F32(3.),
        mass
    );
    vector!(
        vec_field(&e, &mut vm, &mass, "m_Center")?,
        Vec2::new(3., 4.)
    );
    assert_eq!(member(&vm, &mass, "m_Mass")?.as_f32()?, 24.);
    assert!((member(&vm, &mass, "m_RotationalInertia")?.as_f32()? - 40.).abs() < 2e-5);
    call!(
        "PolygonGeometry_InverseTransform_WithPhysicsTransform_Injected",
        poly,
        tr,
        poly
    );
    vector!(first(&mut vm, "vertices")?, Vec2::new(-2., -1.));
    vector!(first(&mut vm, "normals")?, Vec2::NEG_Y);
    call!("PolygonGeometry_ClosestPoint_Injected", poly, point, tmp);
    vector!(e.layouts.vec2(&mut vm, &tmp)?, Vec2::new(2., 1.));
    assert_eq!(
        call!("PolygonGeometry_OverlapPoint_Injected", poly, point),
        Some(Value::I32(0))
    );
    call!("PolygonGeometry_CalculateAABB_Injected", poly, tr, union);
    assert_eq!(
        bounds(&e, &mut vm, &union)?,
        (Vec2::splat(2.), Vec2::new(4., 6.))
    );
    call!(
        "PolygonGeometry_Transform_WithPhysicsTransform_Injected",
        poly,
        tr,
        poly
    );
    vector!(first(&mut vm, "vertices")?, Vec2::new(4., 2.));
    call!(
        "PolygonGeometry_CreateBox_Injected",
        size,
        F32(0.5),
        tr,
        Value::I32(1),
        poly
    );
    vector!(first(&mut vm, "vertices")?, Vec2::new(3.5, 2.5));
    call!(
        "PolygonGeometry_InverseTransform_WithPhysicsTransform_Injected",
        poly,
        tr,
        poly
    );
    call!("PolygonGeometry_CalculateAABB_Injected", poly, tr, union);
    assert_eq!(
        bounds(&e, &mut vm, &union)?,
        (Vec2::splat(2.), Vec2::new(4., 6.))
    );
    call!("PolygonGeometry_ClosestPoint_Injected", poly, point, tmp);
    let corner = Vec2::new(1.5, 0.5);
    vector!(
        e.layouts.vec2(&mut vm, &tmp)?,
        corner + 0.5 * (Vec2::new(3., 4.) - corner).normalize()
    );
    assert_eq!(
        call!("PolygonGeometry_IsValid_Injected", poly),
        Some(Value::I32(1))
    );
    let constructor = vm.find_method(
        asm,
        ty,
        "PolygonGeometry_Create_WithPhysicsTransform_Injected",
        4,
    )?;
    let param = vm
        .assembly(asm)?
        .method(constructor.token)?
        .signature
        .params[0]
        .clone();
    let (_, wrapper) =
        bind::managed_utf16::parameter(&mut vm, asm, &param).context("polygon vertex span")?;
    let span = |vm: &mut Runtime, addr: usize, count: i32| -> Result<Value> {
        let value = vm.default_value(&wrapper)?;
        let dst = byref(vm, value)?;
        bind::extras::put_fields(
            vm,
            &dst,
            &[
                ("begin", Value::NativeInt(addr as isize)),
                ("length", Value::I32(count)),
            ],
        )?;
        Ok(dst)
    };
    let mem = vm.allocate_domain_storage(3 * 144 + 4, 8)?;
    {
        // CreatePolygons returns a tracked array of convex cells, not a hull
        // around the entire L. Transform (+90°, then +3,+4) precedes scaling.
        let buffer_ty = e.managed_type(&vm, &format!("{ty}+PhysicsBuffer"))?;
        let initial = vm.default_value(&buffer_ty)?;
        let buffer = byref(&mut vm, initial)?;
        assert_eq!(vm.unmanaged_size(&polygon_ty)?, Some(144));
        let scale = e.layouts.new_vec2(&mut vm, Vec2::new(2., 1.))?;
        let scale = byref(&mut vm, scale)?;
        let mut contour = [
            Vec2::ZERO,
            Vec2::new(3., 0.),
            Vec2::new(3., 1.),
            Vec2::ONE,
            Vec2::new(1., 3.),
            Vec2::new(0., 3.),
        ];
        let pts = span(&mut vm, mem, contour.len() as i32)?;
        for delaunay in [0, 1] {
            contour.reverse();
            let data: Vec<u8> = contour
                .iter()
                .flat_map(|p| p.to_array())
                .flat_map(f32::to_le_bytes)
                .collect();
            vm.write_native(mem, &data)?;
            call!(
                "PolygonGeometry_CreatePolygons_Injected",
                pts,
                tr,
                scale,
                F32(0.125),
                Value::I32(delaunay),
                Value::I32(3),
                buffer
            );
            let addr = member(&vm, &buffer, "m_Buffer")?.as_native_int()? as usize;
            let count = member(&vm, &buffer, "m_Size")?.as_i32()? as usize;
            assert_eq!(member(&vm, &buffer, "m_Allocator")?.as_i32()?, 3);
            assert!((2..=4).contains(&count), "convex cell count {count}");
            let cells = vm.read_native(addr, count * 144)?;
            let mut area = 0.;
            let mut covered = false;
            for row in cells.chunks_exact(144) {
                let value = vm.native_value_from_image(&polygon_ty, row)?;
                let cell = polygon::Polygon::read(&e, &mut vm, &value)?;
                assert!((3..=8).contains(&cell.count));
                assert_eq!(cell.radius, 0.125);
                assert!(cell.project(Vec2::new(2., 6.)).1 > 0.);
                covered |= cell.project(Vec2::new(5., 6.)).1 == 0.;
                for (i, (a, b)) in cell.edges().enumerate() {
                    area += a.perp_dot(b) * 0.5;
                    assert!((cell.n[i].length_squared() - 1.).abs() < 1e-5);
                    assert!((b - a).dot(cell.n[i]).abs() < 1e-5);
                }
            }
            assert!(
                covered && (area - 10.).abs() < 1e-5,
                "coverage {covered}, area {area}"
            );
            assert_eq!(vm.read_native(mem, data.len())?, data);
            bind::collections::release_temp_job(&e, &mut vm, addr)?;
            assert!(vm.check_guest_range(addr, 1).is_err());
        }
        let zero = e.layouts.new_vec2(&mut vm, Vec2::ZERO)?;
        let zero = byref(&mut vm, zero)?;
        for (n, factor, radius, alloc) in [
            (2, &scale, 0., 3),
            (6, &scale, -1., 3),
            (6, &scale, f32::NAN, 3),
            (6, &scale, 0., 1),
            (6, &zero, 0., 3),
        ] {
            let input = span(&mut vm, mem, n)?;
            let factor = (*factor).clone();
            call!(
                "PolygonGeometry_CreatePolygons_Injected",
                input,
                tr,
                factor,
                F32(radius),
                Value::I32(0),
                Value::I32(alloc),
                buffer
            );
            assert_eq!(member(&vm, &buffer, "m_Buffer")?.as_native_int()?, 0);
            assert_eq!(member(&vm, &buffer, "m_Size")?.as_i32()?, 0);
            assert_eq!(member(&vm, &buffer, "m_Allocator")?.as_i32()?, 1);
        }
    }
    let mut bytes = vec![];
    for v in [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ZERO, Vec2::splat(0.2)] {
        bytes.extend(v.x.to_le_bytes());
        bytes.extend(v.y.to_le_bytes());
    }
    vm.write_native(mem, &bytes)?;
    let pts = span(&mut vm, mem, 5)?;
    let mat = glam::Mat4::from_scale_rotation_translation(
        glam::Vec3::new(-2., 4., 8.),
        glam::Quat::IDENTITY,
        glam::Vec3::new(4., 1., 0.),
    );
    let matrix = e.layouts.new_mat4(&mut vm, mat)?;
    let matrix = byref(&mut vm, matrix)?;
    call!(
        "PolygonGeometry_Create_WithMatrix_Injected",
        pts,
        F32(0.25),
        matrix,
        poly
    );
    assert_eq!(member(&vm, &poly, "m_Count")?.as_i32()?, 3);
    assert_eq!(member(&vm, &poly, "m_Radius")?.as_f32()?, 0.25);
    vector!(
        vec_field(&e, &mut vm, &poly, "m_Centroid")?,
        Vec2::new(4. - 2. / 3., 1. + 4. / 3.)
    );
    call!(
        "PolygonGeometry_InverseTransform_WithMatrix_Injected",
        poly,
        matrix,
        Value::I32(1),
        poly
    );
    vector!(
        vec_field(&e, &mut vm, &poly, "m_Centroid")?,
        Vec2::splat(1. / 3.)
    );
    assert_eq!(member(&vm, &poly, "m_Radius")?.as_f32()?, 0.125);
    call!(
        "PolygonGeometry_Transform_WithMatrix_Injected",
        poly,
        matrix,
        Value::I32(1),
        poly
    );
    vector!(
        vec_field(&e, &mut vm, &poly, "m_Centroid")?,
        Vec2::new(4. - 2. / 3., 1. + 4. / 3.)
    );
    assert_eq!(member(&vm, &poly, "m_Radius")?.as_f32()?, 1.);
    assert_eq!(
        call!("PolygonGeometry_IsValid_Injected", poly),
        Some(Value::I32(1))
    );
    call!(
        "PolygonGeometry_InverseTransform_WithMatrix_Injected",
        poly,
        matrix,
        Value::I32(0),
        poly
    );
    assert_eq!(member(&vm, &poly, "m_Radius")?.as_f32()?, 1.);
    call!(
        "PolygonGeometry_Create_WithPhysicsTransform_Injected",
        pts,
        F32(0.25),
        tr,
        poly
    );
    assert_eq!(member(&vm, &poly, "m_Count")?.as_i32()?, 3);
    assert_eq!(member(&vm, &poly, "m_Radius")?.as_f32()?, 0.25);
    vector!(
        vec_field(&e, &mut vm, &poly, "m_Centroid")?,
        Vec2::new(3. - 1. / 3., 4. + 1. / 3.)
    );
    let extra = member(&vm, &poly, "vertices")?;
    let mut extra = byref(&mut vm, extra)?;
    let inside = e.layouts.new_vec2(&mut vm, Vec2::new(2.8, 4.2))?;
    bind::extras::put_fields(&mut vm, &extra, &[("m_Vertex3", inside)])?;
    extra = deref(&vm, &extra)?;
    bind::extras::put_fields(
        &mut vm,
        &poly,
        &[("vertices", extra), ("m_Count", Value::I32(4))],
    )?;
    assert_eq!(
        call!("PolygonGeometry_IsValid_Injected", poly),
        Some(Value::I32(0))
    );
    call!("PolygonGeometry_Validate_Injected", poly, poly);
    assert_eq!(member(&vm, &poly, "m_Count")?.as_i32()?, 3);
    assert_eq!(
        call!("PolygonGeometry_IsValid_Injected", poly),
        Some(Value::I32(1))
    );
    if e.since(6000, 5) {
        let value = deref(&vm, &poly)?;
        let row = vm.native_value_image(&polygon_ty, &value)?;
        assert_eq!(row.len(), 144);
        vm.write_native(mem, &row)?;
        vm.write_native(mem + 144, &[0x7f; 144])?;
        vm.write_native(mem + 288, &row)?;
        vm.write_native(mem + 432, &[0xab; 4])?;
        let rows = span(&mut vm, mem, 3)?;
        call!(
            "PolygonGeometry_InverseTransformSpan_WithPhysicsTransform_Injected",
            rows,
            tr
        );
        let bytes = vm.read_native(mem, 144)?;
        let v = vm.native_value_from_image(&polygon_ty, &bytes)?;
        vector!(
            vec_field(&e, &mut vm, &v, "m_Centroid")?,
            Vec2::splat(1. / 3.)
        );
        assert_eq!(vm.read_native(mem + 144, 144)?, [0; 144]);
        assert_eq!(vm.read_native(mem + 288, 144)?, bytes);
        call!(
            "PolygonGeometry_TransformSpan_WithPhysicsTransform_Injected",
            rows,
            tr
        );
        let transformed = vm.read_native(mem + 288, 144)?;
        let back = vm.native_value_from_image(&polygon_ty, &transformed)?;
        vector!(
            vec_field(&e, &mut vm, &back, "m_Centroid")?,
            Vec2::new(3. - 1. / 3., 4. + 1. / 3.)
        );
        assert_eq!(vm.read_native(mem + 432, 4)?, [0xab; 4]);
        call!(
            "PolygonGeometry_TransformSpan_WithMatrix_Injected",
            rows,
            matrix,
            Value::I32(1)
        );
        let data = vm.read_native(mem + 288, 144)?;
        let v = vm.native_value_from_image(&polygon_ty, &data)?;
        assert_eq!(member(&vm, &v, "m_Radius")?.as_f32()?, 2.);
        vector!(
            vec_field(&e, &mut vm, &v, "m_Centroid")?,
            Vec2::new(4. - 2. * (3. - 1. / 3.), 1. + 4. * (4. + 1. / 3.))
        );
        call!(
            "PolygonGeometry_InverseTransformSpan_WithMatrix_Injected",
            rows,
            matrix,
            Value::I32(0)
        );
        let transformed = vm.read_native(mem + 288, 144)?;
        let v = vm.native_value_from_image(&polygon_ty, &transformed)?;
        assert_eq!(member(&vm, &v, "m_Radius")?.as_f32()?, 2.);
        vector!(
            vec_field(&e, &mut vm, &v, "m_Centroid")?,
            Vec2::new(3. - 1. / 3., 4. + 1. / 3.)
        );
        assert_eq!(vm.read_native(mem + 144, 144)?, [0; 144]);
        assert_eq!(vm.read_native(mem + 432, 4)?, [0xab; 4]);
        let invalid = span(&mut vm, mem, 4)?;
        let m = vm.find_method(
            asm,
            ty,
            "PolygonGeometry_TransformSpan_WithPhysicsTransform_Injected",
            2,
        )?;
        assert!(vm.invoke(m, &[invalid, tr]).is_err());
        assert_eq!(vm.read_native(mem + 288, 144)?, transformed);
    }
    eprintln!(
        "{version} {module} exercised {} MethodDefs {exercised:x?}",
        exercised.len()
    );
    Ok(())
}
