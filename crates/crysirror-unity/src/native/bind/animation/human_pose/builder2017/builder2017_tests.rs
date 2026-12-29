// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};
use anyhow::{Context, Result};
use crysirror_dotnet::clr::TypeHandle;
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    variant: u8,
    nodes: Vec<(i32, String, [f32; 10])>,
    description: Vec<(String, [f32; 10])>,
    roles: Vec<(String, String)>,
    valid: bool,
    native: Option<Native>,
    body: Option<[f32; 7]>,
    muscles: Option<Vec<f32>>,
    set_body: Option<[f32; 7]>,
    set_live: Vec<[f32; 10]>,
}

type Skeleton = (Vec<u32>, Vec<[i32; 2]>, Vec<Option<[f32; 22]>>);

#[derive(Deserialize)]
struct Native {
    full: Skeleton,
    compact: Skeleton,
    roles: [i32; 25],
    mass: [f32; 25],
    root: [f32; 12],
    source_pose: Vec<[f32; 12]>,
    reference_pose: Vec<[f32; 12]>,
    neutral: Vec<[f32; 12]>,
    #[serde(rename = "compactToSource")]
    compact_to_source: Vec<i32>,
    #[serde(rename = "sourceToCompact")]
    source_to_compact: Vec<i32>,
}

fn fields(
    vm: &mut Runtime,
    ty: &TypeHandle,
) -> R<HashMap<String, crysirror_dotnet::clr::value::FieldHandle>> {
    vm.instance_fields(ty)?
        .into_iter()
        .map(|f| Ok((vm.assembly(f.assembly)?.field(f.token)?.name.clone(), f)))
        .collect()
}

fn value(vm: &mut Runtime, ty: &TypeHandle, assignments: &[(&str, Value)]) -> R<Value> {
    let fs = fields(vm, ty)?;
    let raw = vm.default_value(ty)?;
    let obj = vm.box_value(raw, ty)?.as_object()?;
    for (name, val) in assignments {
        vm.write_byref(&target(obj, fs[*name].clone()), val.clone())?;
    }
    vm.read_byref(&ManagedByRef::Boxed(obj))
}

fn target(
    obj: crysirror_dotnet::clr::ObjectRef,
    field: crysirror_dotnet::clr::value::FieldHandle,
) -> ManagedByRef {
    ManagedByRef::StructField {
        parent: Box::new(ManagedByRef::Boxed(obj)),
        field: field.into(),
    }
}

fn actual_scene(e: &Engine, ids: &[i32]) -> R<Vec<[f32; 10]>> {
    let w = e.world()?;
    ids.iter()
        .map(|&id| {
            let t = w.tr(id)?;
            let mut a = [0.; 10];
            a[..3].copy_from_slice(&t.position.to_array());
            a[3..7].copy_from_slice(&t.rotation.to_array());
            a[7..].copy_from_slice(&t.scale.to_array());
            Ok(a)
        })
        .collect()
}

fn arr<'a>(f: &'a Fields, path: &str) -> &'a [F] {
    let Some(F::Array(a)) = props::field(f, path) else {
        panic!("{path} array");
    };
    a
}

fn integers(f: &Fields, path: &str) -> Vec<i64> {
    arr(f, path)
        .iter()
        .map(|x| props::num(Some(x)).unwrap() as i64)
        .collect()
}

fn vecs(f: &Fields, path: &str, n: usize) -> Vec<f32> {
    props::floats(props::field(f, path), n).unwrap_or_else(|| panic!("{path} float vector"))
}

fn close<const N: usize>(a: &[f32], b: [f32; N], tolerance: f32, what: &str) -> f32 {
    let err = a
        .iter()
        .copied()
        .zip(b)
        .map(|(a, b)| (a - b).abs())
        .fold(0., f32::max);
    assert_eq!(a.len(), N, "{what}");
    assert!(err < tolerance, "{what}: {err:.9}, {a:?} vs {b:?}");
    err
}

fn quat_close(a: &[f32], mut b: [f32; 4], what: &str) -> f32 {
    if Quat::from_slice(a).dot(Quat::from_array(b)) < 0. {
        b = b.map(|x| -x);
    }
    close(a, b, 3e-5, what)
}

fn skeleton(src: &Fields, path: &str, expected: &Skeleton) -> f32 {
    let mut worst = 0_f32;
    assert_eq!(
        integers(src, &format!("{path}.m_ID")),
        expected.0.iter().map(|x| i64::from(*x)).collect::<Vec<_>>()
    );
    let nodes = arr(src, &format!("{path}.m_Node"));
    assert_eq!(nodes.len(), expected.1.len());
    for (i, pair) in expected.1.iter().enumerate() {
        for (field, k) in ["m_ParentId", "m_AxesId"].into_iter().zip(pair) {
            assert_eq!(
                props::num(props::field(src, &format!("{path}.m_Node.{i}.{field}"))),
                Some(f64::from(*k))
            );
        }
        if let Some(a) = expected.2[i] {
            let ae = format!("{path}.m_AxesArray.{}", pair[1]);
            for (name, refv) in [("m_PreQ", &a[..4]), ("m_PostQ", &a[4..8])] {
                worst = worst.max(quat_close(
                    &vecs(src, &format!("{ae}.{name}"), 4),
                    refv.try_into().unwrap(),
                    name,
                ));
            }
            for (name, refv) in [
                ("m_Sgn", &a[8..12]),
                ("m_Limit.m_Min", &a[12..16]),
                ("m_Limit.m_Max", &a[16..20]),
            ] {
                worst = worst.max(close(
                    &vecs(src, &format!("{ae}.{name}"), 4),
                    <[f32; 4]>::try_from(refv).unwrap(),
                    3e-5,
                    name,
                ));
            }
            worst = worst.max(close(
                &[props::num(props::field(src, &format!("{ae}.m_Length"))).unwrap() as f32],
                [a[20]],
                3e-5,
                "axis length",
            ));
            assert_eq!(
                props::num(props::field(src, &format!("{ae}.m_Type"))),
                Some(f64::from(a[21]))
            );
        }
    }
    worst
}

fn compare_pose(src: &Fields, path: &str, p: &[[f32; 12]]) -> f32 {
    let mut e = 0_f32;
    for (i, w) in p.iter().enumerate() {
        let row = format!("{path}.{i}");
        e = e.max(close::<3>(
            &vecs(src, &format!("{row}.t"), 3),
            w[..3].try_into().unwrap(),
            3e-5,
            &row,
        ));
        e = e.max(quat_close(
            &vecs(src, &format!("{row}.q"), 4),
            w[4..8].try_into().unwrap(),
            &row,
        ));
        e = e.max(close::<3>(
            &vecs(src, &format!("{row}.s"), 3),
            w[8..11].try_into().unwrap(),
            3e-5,
            &row,
        ));
    }
    e
}

#[test]
#[ignore = "requires installed Unity 2017.4.24f1 AnimationModule"]
fn installed_ec_2017_builder_matches_stock_humanoid_assets_and_public_pose() -> Result<()> {
    let game = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2017")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(game.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(game.join("UnityEngine.CoreModule.dll"))?)?;
    vm.load_assembly(&std::fs::read(
        game.join("UnityEngine.SharedInternalsModule.dll"),
    )?)?;
    let anim = vm.load_assembly(&std::fs::read(
        game.join("UnityEngine.AnimationModule.dll"),
    )?)?;
    let e = session::empty_engine("2017.4.24f1", [640, 480]);
    bind::install(&mut vm, &e);
    let scene = e
        .world()?
        .new_scene("authored-ref", "authored-ref.unity", 0);
    e.world()?.active_scene = scene;
    let build = vm.find_method(anim, "UnityEngine.AvatarBuilder", "BuildHumanAvatar", 2)?;
    let valid = vm.find_method(anim, "UnityEngine.Avatar", "get_isValid", 0)?;
    let human = vm.find_method(anim, "UnityEngine.Avatar", "get_isHuman", 0)?;
    let name = vm.find_method(core, "UnityEngine.Object", "get_name", 0)?;
    let sk_ty = vm.find_type(anim, "UnityEngine.SkeletonBone")?;
    let bone_ty = vm.find_type(anim, "UnityEngine.HumanBone")?;
    let limit_ty = vm.find_type(anim, "UnityEngine.HumanLimit")?;
    let desc_ty = vm.find_type(anim, "UnityEngine.HumanDescription")?;
    let handler_ty = vm.find_type(anim, POSE)?;
    let constructor = vm.find_method(anim, POSE, ".ctor", 2)?;
    let getter = vm.find_method(anim, POSE, "GetHumanPose", 1)?;
    let setter = vm.find_method(anim, POSE, "SetHumanPose", 1)?;
    let dispose = vm.find_method(anim, POSE, "Dispose", 0)?;
    let pose_ty = vm.find_type(anim, "UnityEngine.HumanPose")?;
    let pose_fields = fields(&mut vm, &pose_ty)?;
    let all: Vec<Fixture> = serde_json::from_str(include_str!(
        "../../../../../../tests/fixtures/LegacyAvatarBuilder2017.json"
    ))?;
    assert_eq!(all.len(), 12);

    for f in all {
        let i = f.variant;
        let mut ids = Vec::new();
        for &(p, ref name, raw) in &f.nodes {
            let go = bind::core::create_game_object(&e, &mut vm, None, name, false)?;
            let mut w = e.world()?;
            let id = w.transform_of(go)?;
            if p >= 0 {
                w.set_parent(id, Some(ids[p as usize]), false)?;
            }
            let t = w.tr_mut(id)?;
            t.position = Vec3::from_slice(&raw[..3]);
            t.rotation = Quat::from_slice(&raw[3..7]);
            t.scale = Vec3::from_slice(&raw[7..]);
            ids.push(id);
        }
        let before = actual_scene(&e, &ids)?;
        let mut skeletons = Vec::new();
        for (label, t) in &f.description {
            let s = Value::Object(vm.string(label)?);
            let pos = e.layouts.make(&mut vm, "UnityEngine.Vector3", &t[..3])?;
            let rot = e
                .layouts
                .make(&mut vm, "UnityEngine.Quaternion", &t[3..7])?;
            let scale = e.layouts.make(&mut vm, "UnityEngine.Vector3", &t[7..])?;
            skeletons.push(value(
                &mut vm,
                &sk_ty,
                &[
                    ("name", s),
                    ("position", pos),
                    ("rotation", rot),
                    ("scale", scale),
                ],
            )?);
        }
        let mut bones = Vec::new();
        for (role, label) in &f.roles {
            let role_name = Value::Object(vm.string(role)?);
            let bone_name = Value::Object(vm.string(label)?);
            let lim = if ["Spine", "LeftUpperArm", "RightLowerLeg"].contains(&role.as_str()) {
                let lo = e
                    .layouts
                    .make(&mut vm, "UnityEngine.Vector3", &[-83., -39., -45.])?;
                let hi = e
                    .layouts
                    .make(&mut vm, "UnityEngine.Vector3", &[39., 98., 65.])?;
                let first = f
                    .nodes
                    .iter()
                    .position(|(_, n, _)| n == label)
                    .and_then(|j| f.nodes.iter().find(|(p, _, _)| *p == j as i32));
                let len = first.map_or(0.4, |(_, _, t)| Vec3::from_slice(&t[..3]).length());
                value(
                    &mut vm,
                    &limit_ty,
                    &[
                        ("m_Min", lo),
                        ("m_Max", hi),
                        ("m_AxisLength", Value::F32(len)),
                        ("m_UseDefaultValues", Value::I32(0)),
                    ],
                )?
            } else {
                value(&mut vm, &limit_ty, &[("m_UseDefaultValues", Value::I32(1))])?
            };
            bones.push(value(
                &mut vm,
                &bone_ty,
                &[
                    ("m_HumanName", role_name),
                    ("m_BoneName", bone_name),
                    ("limit", lim),
                ],
            )?);
        }
        let bones = Value::Object(vm.new_array(bone_ty.clone(), bones)?);
        let sk = Value::Object(vm.new_array(sk_ty.clone(), skeletons)?);
        let desc = value(
            &mut vm,
            &desc_ty,
            &[
                ("human", bones),
                ("skeleton", sk),
                ("m_ArmTwist", Value::F32(0.5)),
                ("m_ForeArmTwist", Value::F32(0.5)),
                ("m_UpperLegTwist", Value::F32(0.5)),
                ("m_LegTwist", Value::F32(0.5)),
                ("m_ArmStretch", Value::F32(0.05)),
                ("m_LegStretch", Value::F32(0.05)),
            ],
        )?;
        let (root, go) = {
            let w = e.world()?;
            (w.wrapper(ids[0])?, w.wrapper(w.tr(ids[0])?.go)?)
        };
        let a = vm
            .invoke(build.clone(), &[go.clone(), desc.clone()])
            .with_context(|| format!("public AvatarBuilder {i}"))?
            .unwrap();
        assert!(
            !a.is_null(),
            "stock returns owned invalid Avatar for case {i}"
        );
        assert_eq!(
            vm.invoke(valid.clone(), &[a.clone()])?.unwrap().as_i32()?,
            i32::from(f.valid),
            "{i}"
        );
        assert_eq!(
            vm.invoke(human.clone(), &[a.clone()])?.unwrap().as_i32()?,
            i32::from(f.valid),
            "{i}"
        );
        let obj_name = vm.invoke(name.clone(), &[a.clone()])?.unwrap();
        assert_eq!(
            text(&vm, &obj_name)?,
            "",
            "stock runtime-created Avatar name"
        );
        assert_eq!(
            before,
            actual_scene(&e, &ids)?,
            "constructing Avatar must not write scene transforms"
        );
        let Some(n) = f.native else {
            continue;
        };
        let asset = e.world()?.id(&a)?;
        let (source, _) = props::component_fields(&e, asset)?;
        let axis_err = skeleton(&source, &format!("{HUMAN}.m_Skeleton.data"), &n.compact);
        skeleton(&source, FULL, &n.full);
        assert_eq!(
            integers(&source, "m_Avatar.m_HumanSkeletonIndexArray"),
            n.compact_to_source
                .iter()
                .copied()
                .map(i64::from)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            integers(&source, "m_Avatar.m_HumanSkeletonReverseIndexArray"),
            n.source_to_compact
                .iter()
                .copied()
                .map(i64::from)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            integers(&source, &format!("{HUMAN}.m_HumanBoneIndex")),
            n.roles.map(i64::from).to_vec()
        );
        let masses = arr(&source, &format!("{HUMAN}.m_HumanBoneMass"))
            .iter()
            .map(|v| props::num(Some(v)).unwrap() as f32)
            .collect::<Vec<_>>();
        close(&masses, n.mass, 1e-6, "native mass ratios");
        for (key, p) in [
            ("m_Avatar.m_AvatarSkeletonPose.data.m_X", &n.source_pose),
            ("m_Avatar.m_DefaultPose.data.m_X", &n.reference_pose),
            ("m_Avatar.m_Human.data.m_SkeletonPose.data.m_X", &n.neutral),
        ] {
            compare_pose(&source, key, p);
        }
        close::<3>(
            &vecs(&source, &format!("{HUMAN}.m_RootX.t"), 3),
            n.root[..3].try_into().unwrap(),
            1e-6,
            "native body center",
        );
        quat_close(
            &vecs(&source, &format!("{HUMAN}.m_RootX.q"), 4),
            n.root[4..8].try_into().unwrap(),
            "native body orientation",
        );
        close(
            &[props::num(props::field(&source, &format!("{HUMAN}.m_Scale"))).unwrap() as f32],
            [n.root[1]],
            1e-6,
            "native human scale",
        );

        let handler = Value::Object(vm.new_object(&handler_ty)?);
        vm.invoke(
            constructor.clone(),
            &[handler.clone(), a.clone(), root.clone()],
        )
        .with_context(|| format!("handler {i} from runtime-built asset"))?;
        let raw = vm.default_value(&pose_ty)?;
        let pose = vm.box_value(raw, &pose_ty)?.as_object()?;
        let _pin = vm.root(pose)?;
        let body_pos = target(pose, pose_fields["bodyPosition"].clone());
        let body_rot = target(pose, pose_fields["bodyRotation"].clone());
        let muscle_target = target(pose, pose_fields["muscles"].clone());
        let invoke_args = [handler.clone(), Value::ByRef(ManagedByRef::Boxed(pose))];
        vm.invoke(getter.clone(), &invoke_args)
            .with_context(|| format!("public GetHumanPose {i}"))?;
        let b = f.body.unwrap();
        let t = vm.read_byref(&body_pos)?;
        let t = e.layouts.vec3(&mut vm, &t)?;
        let body_err = close::<3>(
            &t.to_array(),
            b[..3].try_into().unwrap(),
            3e-5,
            "public body translation",
        );
        let q = vm.read_byref(&body_rot)?;
        let q = e.layouts.quat(&mut vm, &q)?;
        quat_close(
            &q.to_array(),
            b[3..7].try_into().unwrap(),
            "public body rotation",
        );
        let muscle = vm.read_byref(&muscle_target)?;
        let m = vm
            .array_values(&muscle)?
            .iter()
            .map(f32_arg)
            .collect::<R<Vec<_>>>()?;
        let m_err = close(
            &m,
            <Vec<f32> as TryInto<[f32; 95]>>::try_into(f.muscles.unwrap()).unwrap(),
            4e-4,
            "95 public muscles",
        );
        assert_eq!(
            before,
            actual_scene(&e, &ids)?,
            "GetHumanPose must not write scene transforms"
        );

        let s = f.set_body.unwrap();
        e.layouts
            .put_vec3(&mut vm, &Value::ByRef(body_pos), Vec3::from_slice(&s[..3]))?;
        e.layouts
            .put_quat(&mut vm, &Value::ByRef(body_rot), Quat::from_slice(&s[3..]))?;
        let m = vm.new_array(
            TypeHandle::builtin(12),
            (0..95)
                .map(|j| Value::F32((((j * 19) % 37) - 18) as f32 * 0.014))
                .collect(),
        )?;
        vm.write_byref(&muscle_target, Value::Object(m))?;
        vm.invoke(setter.clone(), &invoke_args)
            .with_context(|| format!("public SetHumanPose {i}"))?;
        let after = actual_scene(&e, &ids)?;
        assert_eq!(after.len(), f.set_live.len());
        let mut set_error = 0_f32;
        let mut moved = 0;
        for (j, ((&before, &after), want)) in before.iter().zip(&after).zip(f.set_live).enumerate()
        {
            moved += usize::from(before != after);
            let label = format!("stock Set {i}/{j}");
            set_error = set_error.max(close::<3>(
                &after[..3],
                want[..3].try_into().unwrap(),
                5e-5,
                &label,
            ));
            set_error = set_error.max(quat_close(
                &after[3..7],
                want[3..7].try_into().unwrap(),
                &label,
            ));
            assert_eq!(after[7..], before[7..], "{label}: no scale writes");
            close::<3>(&after[7..], want[7..].try_into().unwrap(), 5e-5, &label);
        }
        assert!(moved > 12, "nontrivial Set");
        vm.invoke(dispose.clone(), &[handler])?;
        eprintln!(
            "2017 AvatarBuilder {i}: {} generated axes max={axis_err:e} Get body={body_err:e} muscle={m_err:e} {} real Set rows max={set_error:e}",
            n.compact.0.len() - 1,
            after.len()
        );

        let Value::Struct(mut unsupported_desc) = desc else {
            panic!("description struct");
        };
        let desc_fields = fields(&mut vm, &desc_ty)?;
        for (field, value) in &mut unsupported_desc.fields {
            if *field == desc_fields["m_HasTranslationDoF"] {
                *value = Value::I32(1);
            }
        }
        let result = vm.invoke(build.clone(), &[go, Value::Struct(unsupported_desc)]);
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("translation DoF rig")
        );
        assert_eq!(
            actual_scene(&e, &ids)?,
            after,
            "unsupported builder must not mutate scene"
        );
    }
    Ok(())
}
