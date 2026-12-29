// SPDX-License-Identifier: MPL-2.0
use super::super::tests::{Authored, local, packed};
use super::*;
use crate::native::{bind, session};
use anyhow::{Context, Result};
use crysirror_dotnet::clr::TypeHandle;
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    rig: Authored,
    cases: Vec<Case>,
}
#[derive(Deserialize)]
struct Case {
    input: Vec<[f32; 10]>,
    expected: Vec<f32>,
    external: bool,
    rename: bool,
}

#[test]
#[ignore = "requires installed Unity 2017.4.24f1 AnimationModule"]
fn installed_ec_2017_get_pose_matches_stock_and_preserves_rejected_outputs() -> Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2017")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for dll in [
        "mscorlib",
        "UnityEngine.CoreModule",
        "UnityEngine.SharedInternalsModule",
    ] {
        vm.load_assembly(&std::fs::read(dir.join(format!("{dll}.dll")))?)?;
    }
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.AnimationModule.dll"))?)?;
    let e = session::empty_engine("2017.4.24f1", [640, 480]);
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("GetFixture", "GetFixture.unity", 0);
    e.world()?.active_scene = scene;
    let avatar_ty = vm.find_type(asm, "UnityEngine.Avatar")?;
    let handler_ty = vm.find_type(asm, POSE)?;
    let ty = vm.find_type(asm, "UnityEngine.HumanPose")?;
    let ctor = vm.find_method(asm, POSE, ".ctor", 2)?;
    let getter = vm.find_method(asm, POSE, "GetHumanPose", 1)?;
    let mut fields = HashMap::new();
    for f in vm.instance_fields(&ty)? {
        fields.insert(vm.assembly(f.assembly)?.field(f.token)?.name.clone(), f);
    }
    let mut instances: Vec<Fixture> = serde_json::from_str(include_str!(
        "../../../../../../../../tests/fixtures/LegacyHumanPoseGet2017.json"
    ))?;
    let fingers: Vec<Fixture> = serde_json::from_str(include_str!(
        "../../../../../../../../tests/fixtures/LegacyHumanPoseGetFingers2017.json"
    ))?;
    instances.extend(fingers);
    let first_tdof = instances.len();
    let tdof: Vec<Fixture> = serde_json::from_str(include_str!(
        "../../../../../../../../tests/fixtures/LegacyHumanPoseGetTDoF2017.json"
    ))?;
    instances.extend(tdof);
    let indirect: Vec<Authored> = serde_json::from_str(include_str!(
        "../../../../../../../../tests/fixtures/LegacyHumanPoseSetNonadjacent2017.json"
    ))?;
    let go = |vm: &mut Runtime, name: &str| -> R<i32> {
        let id = bind::core::create_game_object(&e, vm, None, name, false)?;
        e.world()?.transform_of(id)
    };
    let create = |vm: &mut Runtime, source: Fields, root: i32| -> R<Value> {
        let avatar = vm.new_object(&avatar_ty)?;
        material::new_asset(&e, vm, avatar, 90, "authored Get profile", source)?;
        let handler = Value::Object(vm.new_object(&handler_ty)?);
        let wrapper = e.world()?.wrapper(root)?;
        vm.invoke(
            ctor.clone(),
            &[handler.clone(), Value::Object(avatar), wrapper],
        )?;
        Ok(handler)
    };
    let mut maxima = [0.0_f32; 3];
    let mut count = [[0; 2]; 2];
    let mut active_maxima = [0.0_f32; 3];
    let mut finger_max = 0.0_f32;
    let mut finger_lanes = 0;
    for (variant, i) in instances.iter().enumerate() {
        let f = &i.rig;
        let has_fingers = f.mapping.len() == 53;
        for (case, c) in i.cases.iter().enumerate() {
            let mut ids = Vec::new();
            let mut paths = Vec::<String>::new();
            let mut all = (0..f.full)
                .map(|n| format!("unbound-{n}"))
                .collect::<Vec<_>>();
            for (n, &src) in f.mapping.iter().enumerate() {
                let name = format!("joint-{n}");
                let id = go(&mut vm, &name)?;
                if n == 0 {
                    if c.external {
                        let p = go(&mut vm, "external-parent")?;
                        let mut w = e.world()?;
                        let tr = w.tr_mut(p)?;
                        tr.position = Vec3::new(12., -5., 8.);
                        tr.rotation = Quat::from_rotation_y(1.1);
                        tr.scale = Vec3::new(0.73, 1.38, 1.89);
                        w.set_parent(id, Some(p), false)?;
                    }
                    paths.push(String::new());
                } else {
                    let par = f.parents[n] as usize;
                    e.world()?.set_parent(id, Some(ids[par]), false)?;
                    paths.push(if paths[par].is_empty() {
                        name
                    } else {
                        format!("{}/{name}", paths[par])
                    });
                }
                let t = local(&c.input[n]);
                let mut w = e.world()?;
                let tr = w.tr_mut(id)?;
                tr.position = t.translation;
                tr.rotation = t.rotation;
                // 7C5390 excludes Transform scale. Deliberately make scene
                // scales differ from stock's initialized unit pose scratch.
                tr.scale = Vec3::new(1.15 + n as f32 * 0.01, 0.74, 1.42);
                all[src] = paths[n].clone();
                ids.push(id);
            }
            let source = f.source(&all);
            let handler = create(&mut vm, source.clone(), ids[0])?;
            if c.rename {
                let owned = e.world()?.owner(ids[9])?;
                e.world()?.obj_mut(owned)?.name = "renamed-after-inverse-binding".into();
            }
            let v = vm.default_value(&ty)?;
            let obj = vm.box_value(v, &ty)?.as_object()?;
            let _root = vm.root(obj)?;
            let field = |name: &str| ManagedByRef::StructField {
                parent: Box::new(ManagedByRef::Boxed(obj)),
                field: (fields[name].clone()).into(),
            };
            let body = Value::ByRef(field("bodyPosition"));
            let orientation = Value::ByRef(field("bodyRotation"));
            e.layouts
                .put_vec3(&mut vm, &body, Vec3::new(-7., 11., 13.))?;
            e.layouts
                .put_quat(&mut vm, &orientation, Quat::from_rotation_y(1.2))?;
            let m = vm.new_array(TypeHandle::builtin(12), vec![Value::F32(-19.); 95])?;
            vm.write_byref(&field("muscles"), Value::Object(m))?;
            let live_before = {
                let w = e.world()?;
                ids.iter()
                    .map(|&id| packed(&w, id))
                    .collect::<R<Vec<_>>>()?
            };
            let call = [handler.clone(), Value::ByRef(ManagedByRef::Boxed(obj))];
            vm.invoke(getter.clone(), &call)
                .map_err(|e| anyhow::anyhow!("positive {variant}/{case}: {e:#}"))?;
            let read = |vm: &mut Runtime| -> R<(Vec3, Quat, Vec<f32>)> {
                let p = e.layouts.vec3(vm, &body)?;
                let q = e.layouts.quat(vm, &orientation)?;
                let a = vm.read_byref(&field("muscles"))?;
                assert_eq!(a.as_object()?, m);
                let m = vm
                    .array_values(&a)?
                    .iter()
                    .map(f32_arg)
                    .collect::<R<Vec<_>>>()?;
                Ok((p, q, m))
            };
            let result = read(&mut vm)?;
            let q = Quat::from_slice(&c.expected[3..7]);
            let errs = [
                (result.0 - Vec3::from_slice(&c.expected[..3]))
                    .abs()
                    .max_element(),
                (result.1 - q)
                    .to_array()
                    .into_iter()
                    .map(f32::abs)
                    .fold(0., f32::max),
                result
                    .2
                    .iter()
                    .zip(&c.expected[7..])
                    .map(|(x, y)| (x - y).abs())
                    .fold(0., f32::max),
            ];
            for (a, b) in maxima.iter_mut().zip(errs) {
                *a = a.max(b);
            }
            assert!(
                errs.into_iter().all(|x| x < 2e-5),
                "{variant}/{case}: {errs:?}"
            );
            let translation = usize::from(variant >= first_tdof);
            count[translation][usize::from(has_fingers)] += result.2.len();
            if translation == 1 {
                for (a, b) in active_maxima.iter_mut().zip(errs) {
                    *a = a.max(b);
                }
            }
            if has_fingers {
                for (&actual, &expected) in result.2[55..].iter().zip(&c.expected[62..]) {
                    finger_max = finger_max.max((actual - expected).abs());
                    finger_lanes += 1;
                }
                if case == 1 {
                    // A neutral or body-only implementation cannot pass.
                    assert_eq!(result.2[55..].iter().filter(|x| x.abs() > 1e-5).count(), 40);
                }
            }
            {
                let w = e.world()?;
                for (&id, row) in ids.iter().zip(&live_before) {
                    assert_eq!(&packed(&w, id)?, row);
                }
            }
            if variant != 0 || case != 1 {
                continue;
            }
            let mut bad = Vec::new();
            let mut malformed = source.clone();
            let h = props::field(&malformed, HUMAN)
                .and_then(super::super::fields)
                .context("human fields")?;
            let mut axes = field_array(h, "m_Skeleton.data.m_AxesArray")
                .context("axes")?
                .to_vec();
            let F::Struct(row) = &mut axes[f.roles[14] as usize] else {
                anyhow::bail!("axes shape")
            };
            props::set_field(row, "m_Type", F::Int(2));
            props::set_field(
                &mut malformed,
                &format!("{HUMAN}.m_Skeleton.data.m_AxesArray"),
                F::Array(axes),
            );
            bad.push((
                "unverified authored skeleton or axes",
                create(&mut vm, malformed, ids[0])?,
            ));
            // Set has independent measured support for this indirect TDoF
            // chain, but the inverse direct-limb algorithm does not.
            let f = &indirect[0];
            let path = (0..f.full)
                .map(|n| {
                    if n == 0 {
                        String::new()
                    } else {
                        format!("indirect-{n}")
                    }
                })
                .collect::<Vec<_>>();
            bad.push((
                "requires a verified direct mode-one hierarchy",
                create(&mut vm, f.source(&path), ids[0])?,
            ));
            let hand_root = go(&mut vm, "hand-rig-root")?;
            let hand = &instances[2].rig;
            let path = (0..hand.full)
                .map(|i| {
                    if i == 0 {
                        String::new()
                    } else {
                        format!("hand-joint-{i}")
                    }
                })
                .collect::<Vec<_>>();
            let expected = hand.source(&path);
            let mut partial = expected.clone();
            props::set_field(
                &mut partial,
                &format!("{HUMAN}.m_HasRightHand"),
                F::Bool(false),
            );
            bad.push((
                "unverified authored skeleton or axes",
                create(&mut vm, partial, hand_root)?,
            ));
            let mut swapped = expected.clone();
            let data = props::field(&expected, HUMAN)
                .and_then(super::super::fields)
                .context("hand metadata")?;
            let left =
                props::field(data, "m_LeftHand.data.m_HandBoneIndex").context("left hand")?;
            let right =
                props::field(data, "m_RightHand.data.m_HandBoneIndex").context("right hand")?;
            props::set_field(
                &mut swapped,
                &format!("{HUMAN}.m_LeftHand.data.m_HandBoneIndex"),
                right.clone(),
            );
            props::set_field(
                &mut swapped,
                &format!("{HUMAN}.m_RightHand.data.m_HandBoneIndex"),
                left.clone(),
            );
            bad.push((
                "requires a verified direct mode-one hierarchy",
                create(&mut vm, swapped, hand_root)?,
            ));
            let blank = go(&mut vm, "empty-get-root")?;
            bad.push((
                "empty or partially bound target hierarchy",
                create(&mut vm, source, blank)?,
            ));
            for (reason, instance) in bad {
                let err = vm
                    .invoke(getter.clone(), &[instance, call[1].clone()])
                    .expect_err("unsupported profile must not write");
                assert!(format!("{err:#}").contains(reason), "{err:#}");
                assert_eq!(read(&mut vm)?, result, "{reason}");
            }
            {
                // Coincident actual joints are a real undefined arc, not a
                // malformed managed array or an intentionally rejected rig.
                let mut w = e.world()?;
                for &id in ids.iter().skip(1) {
                    w.tr_mut(id)?.position = Vec3::ZERO;
                }
            }
            let err = vm
                .invoke(getter.clone(), &call)
                .expect_err("degenerate body must not write");
            assert!(format!("{err:#}").contains("degenerate or non-finite body reconstruction"));
            assert_eq!(read(&mut vm)?, result, "degenerate pose");
        }
    }
    eprintln!(
        "2017 public GetHumanPose: {count:?} body-only/full-hand lane counts; body T/Q/muscle max {maxima:?}; {finger_lanes} actual fingers max {finger_max}"
    );
    assert_eq!(count, [[1520, 760], [760, 760]]);
    eprintln!("direct active TDoF body T/Q/muscle max {active_maxima:?}");
    assert!(active_maxima.into_iter().all(|x| x < 1e-5));
    assert_eq!(finger_lanes, 640);
    assert!(finger_max < 1e-5 && maxima.into_iter().all(|x| x < 1e-5));
    Ok(())
}
