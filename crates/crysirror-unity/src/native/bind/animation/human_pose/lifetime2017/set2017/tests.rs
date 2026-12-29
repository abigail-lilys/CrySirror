// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};
use anyhow::{Context, Result};
use crysirror_dotnet::clr::{TypeHandle, value::ManagedByRef};
use serde::Deserialize;

#[derive(Deserialize)]
pub(super) struct Authored {
    bind: Vec<[f32; 10]>,
    axes: Vec<Option<[f32; 22]>>,
    pub(super) parents: Vec<i32>,
    pub(super) mapping: Vec<usize>,
    pub(super) roles: [i32; 25],
    tdof: bool,
    #[serde(default)]
    nonadjacent: bool,
    variant: u8,
    hands: Option<[[i32; 15]; 2]>,
    mass: [f32; 25],
    scale: f32,
    neutral: [f32; 4],
    twist: [f32; 4],
    cases: Vec<PoseCase>,
    pub(super) full: usize,
}

#[derive(Deserialize)]
struct PoseCase {
    body: [f32; 7],
    muscle: Vec<f32>,
    root: [f32; 10],
    external_parent: bool,
    live: Vec<Option<[f32; 10]>>,
    scales: Vec<Option<[f32; 3]>>,
}

fn stored(f: impl IntoIterator<Item = (String, F)>) -> F {
    F::Struct(Fields(f.into_iter().collect()))
}
fn ints(values: impl IntoIterator<Item = i32>) -> F {
    F::Array(values.into_iter().map(|x| F::Int(i64::from(x))).collect())
}
fn floats(values: &[f32]) -> F {
    F::Floats(values.to_vec())
}
pub(super) fn local(row: &[f32; 10]) -> GatheredLocal {
    GatheredLocal {
        translation: Vec3::from_slice(&row[..3]),
        rotation: Quat::from_slice(&row[3..7]),
        scale: Vec3::from_slice(&row[7..]),
    }
}
pub(super) fn packed(w: &World, id: i32) -> R<[f32; 10]> {
    let t = w.tr(id)?;
    let mut out = [0.; 10];
    out[..3].copy_from_slice(&t.position.to_array());
    out[3..7].copy_from_slice(&t.rotation.to_array());
    out[7..].copy_from_slice(&t.scale.to_array());
    Ok(out)
}
fn euler(x: f32, y: f32, z: f32) -> Quat {
    Quat::from_rotation_y(y.to_radians())
        * Quat::from_rotation_x(x.to_radians())
        * Quat::from_rotation_z(z.to_radians())
}

impl Authored {
    pub(super) fn source(&self, paths: &[String]) -> Fields {
        let mut source = Fields::default();
        let mut put = |k, v| props::set_field(&mut source, k, v);
        let keys = paths
            .iter()
            .map(|path| F::Int(i64::from(crc32(path))))
            .collect::<Vec<_>>();
        put(
            "m_Avatar.m_AvatarSkeleton.data.m_ID",
            F::Array(keys.clone()),
        );
        put(
            "m_Avatar.m_AvatarSkeleton.data.m_Node",
            F::Array(
                (0..paths.len())
                    .map(|j| stored([("m_ParentId".into(), F::Int(if j == 0 { -1 } else { 0 }))]))
                    .collect(),
            ),
        );
        put(
            "m_Avatar.m_HumanSkeletonIndexArray",
            ints(self.mapping.iter().map(|&n| n as i32)),
        );
        put(
            "m_TOS",
            F::Array(
                paths
                    .iter()
                    .zip(&keys)
                    .map(|(path, key)| {
                        stored([
                            ("first".into(), key.clone()),
                            ("second".into(), F::String(path.clone())),
                        ])
                    })
                    .collect(),
            ),
        );
        let mut fields_human = Fields::default();
        let mut hput = |k, v| props::set_field(&mut fields_human, k, v);
        hput(
            "m_Skeleton.data.m_ID",
            F::Array(self.mapping.iter().map(|&i| keys[i].clone()).collect()),
        );
        hput(
            "m_Skeleton.data.m_Node",
            F::Array(
                self.axes
                    .iter()
                    .zip(&self.parents)
                    .enumerate()
                    .map(|(i, (x, parent))| {
                        stored([
                            ("m_ParentId".into(), F::Int(i64::from(*parent))),
                            (
                                "m_AxesId".into(),
                                F::Int(if x.is_some() { i as i64 } else { -1 }),
                            ),
                        ])
                    })
                    .collect(),
            ),
        );
        hput(
            "m_Skeleton.data.m_AxesArray",
            F::Array(
                self.axes
                    .iter()
                    .map(|opt| {
                        let Some(a) = opt else {
                            return F::Struct(Fields::default());
                        };
                        stored([
                            ("m_Type".into(), F::Int(a[0] as i64)),
                            ("m_PreQ".into(), floats(&a[1..5])),
                            ("m_PostQ".into(), floats(&a[5..9])),
                            ("m_Sgn".into(), floats(&a[9..13])),
                            (
                                "m_Limit".into(),
                                stored([
                                    ("m_Min".into(), floats(&a[13..17])),
                                    ("m_Max".into(), floats(&a[17..21])),
                                ]),
                            ),
                        ])
                    })
                    .collect(),
            ),
        );
        hput(
            "m_SkeletonPose.data.m_X",
            F::Array(
                self.bind
                    .iter()
                    .map(|t| {
                        stored([
                            ("t".into(), floats(&t[..3])),
                            ("q".into(), floats(&t[3..7])),
                            ("s".into(), floats(&t[7..])),
                        ])
                    })
                    .collect(),
            ),
        );
        hput("m_HumanBoneIndex", ints(self.roles));
        hput(
            "m_HumanBoneMass",
            F::Array(
                self.mass
                    .into_iter()
                    .map(|f| F::Float(f64::from(f)))
                    .collect(),
            ),
        );
        hput("m_Scale", F::Float(f64::from(self.scale)));
        hput("m_RootX.q", floats(&self.neutral));
        hput("m_HasTDoF", F::Bool(self.tdof));
        hput("m_HasLeftHand", F::Bool(self.hands.is_some()));
        hput("m_HasRightHand", F::Bool(self.hands.is_some()));
        if let Some(hand) = self.hands {
            hput("m_LeftHand.data.m_HandBoneIndex", ints(hand[0]));
            hput("m_RightHand.data.m_HandBoneIndex", ints(hand[1]));
        }
        for (key, val) in [
            "m_ArmTwist",
            "m_ForeArmTwist",
            "m_UpperLegTwist",
            "m_LegTwist",
        ]
        .into_iter()
        .zip(self.twist)
        {
            hput(key, F::Float(f64::from(val)));
        }
        put(HUMAN, F::Struct(fields_human));
        source
    }
}

#[test]
#[ignore = "requires installed Unity 2017.4.24f1 AnimationModule"]
fn installed_ec_2017_set_pose_matches_stock_and_rejects_unsupported_before_write() -> Result<()> {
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
    let scene = e.world()?.new_scene("Fixture", "Fixture.unity", 0);
    e.world()?.active_scene = scene;
    let avatar_ty = vm.find_type(asm, "UnityEngine.Avatar")?;
    let handler_ty = vm.find_type(asm, POSE)?;
    let pose_ty = vm.find_type(asm, "UnityEngine.HumanPose")?;
    let constructor = vm.find_method(asm, POSE, ".ctor", 2)?;
    let setter = vm.find_method(asm, POSE, "SetHumanPose", 1)?;
    let mut fields = HashMap::new();
    for f in vm.instance_fields(&pose_ty)? {
        fields.insert(vm.assembly(f.assembly)?.field(f.token)?.name.clone(), f);
    }
    let mut fixtures: Vec<Authored> = serde_json::from_str(include_str!(
        "../../../../../../../tests/fixtures/LegacyHumanPoseSet2017.json"
    ))?;
    let linked: Vec<Authored> = serde_json::from_str(include_str!(
        "../../../../../../../tests/fixtures/LegacyHumanPoseSetNonadjacent2017.json"
    ))?;
    fixtures.extend(linked);
    let mut rows = [0; 3];
    let mut worst = [0.0_f32; 3];
    let go = |vm: &mut Runtime, name: &str| -> R<i32> {
        let g = bind::core::create_game_object(&e, vm, None, name, false)?;
        e.world()?.transform_of(g)
    };
    for (rig, fixture) in fixtures.iter().enumerate() {
        let profile = if fixture.nonadjacent {
            2
        } else {
            usize::from(fixture.tdof)
        };
        for (ci, c) in fixture.cases.iter().enumerate() {
            let mut ids = Vec::new();
            let mut paths = Vec::<String>::new();
            let create_links = !c.live.iter().skip(1).all(Option::is_none);
            for (bound, &src_i) in fixture.mapping.iter().enumerate() {
                let name = format!("joint-{bound}");
                let id = go(&mut vm, &name)?;
                let t = if bound == 0 {
                    if c.external_parent {
                        let p = go(&mut vm, "external-parent")?;
                        let mut w = e.world()?;
                        let a = w.tr_mut(p)?;
                        a.position = Vec3::new(-3., 7. + f32::from(fixture.variant), 2.);
                        a.rotation = euler(-24., 11., 18.);
                        a.scale = Vec3::new(1.3, 0.7, 1.6);
                        w.set_parent(id, Some(p), false)?;
                    }
                    local(&c.root)
                } else {
                    let parent = fixture.parents[bound] as usize;
                    if create_links {
                        e.world()?.set_parent(id, Some(ids[parent]), false)?;
                    }
                    let mut t = local(&fixture.bind[bound]);
                    if let Some(scale) = c.scales[bound] {
                        t.scale = Vec3::from_array(scale);
                    }
                    t
                };
                let mut w = e.world()?;
                let tr = w.tr_mut(id)?;
                tr.position = t.translation;
                tr.rotation = t.rotation;
                tr.scale = t.scale;
                assert!(src_i < fixture.full);
                paths.push(if bound == 0 {
                    String::new()
                } else {
                    let parent = &paths[fixture.parents[bound] as usize];
                    if parent.is_empty() {
                        name
                    } else {
                        format!("{parent}/{name}")
                    }
                });
                ids.push(id);
            }
            let mut store = (0..fixture.full)
                .map(|i| format!("unbound-{i}"))
                .collect::<Vec<_>>();
            for (n, &slot) in fixture.mapping.iter().enumerate() {
                store[slot] = paths[n].clone();
            }
            let source = fixture.source(&store);
            let avatar = vm.new_object(&avatar_ty)?;
            let avatar_id = material::new_asset(
                &e,
                &mut vm,
                avatar,
                90,
                "stock-derived profile",
                source.clone(),
            )?;
            let handler = Value::Object(vm.new_object(&handler_ty)?);
            let root = e.world()?.wrapper(ids[0])?;
            vm.invoke(
                constructor.clone(),
                &[handler.clone(), Value::Object(avatar), root],
            )?;

            // A distinct handler on the same asset owns a separate lookup
            // and cannot inherit this handler's live transform updates.
            let other_root = go(&mut vm, "other-handler-root")?;
            {
                let mut w = e.world()?;
                let tr = w.tr_mut(other_root)?;
                tr.position = Vec3::new(9., 8., 7.);
                tr.rotation = euler(17., 23., 29.);
                tr.scale = Vec3::new(0.4, 0.7, 1.25);
            }
            let other_initial = {
                let w = e.world()?;
                packed(&w, other_root)?
            };
            let other_handler = Value::Object(vm.new_object(&handler_ty)?);
            let other_wrapper = e.world()?.wrapper(other_root)?;
            vm.invoke(
                constructor.clone(),
                &[other_handler.clone(), Value::Object(avatar), other_wrapper],
            )?;
            assert_ne!(
                vm.get_field(handler.as_object()?, "m_Ptr")?
                    .as_native_int()?,
                vm.get_field(other_handler.as_object()?, "m_Ptr")?
                    .as_native_int()?
            );

            let v = vm.default_value(&pose_ty)?;
            let obj = vm.box_value(v, &pose_ty)?.as_object()?;
            let _root = vm.root(obj)?;
            let target = |name: &str| ManagedByRef::StructField {
                parent: Box::new(ManagedByRef::Boxed(obj)),
                field: (fields[name].clone()).into(),
            };
            e.layouts.put_vec3(
                &mut vm,
                &Value::ByRef(target("bodyPosition")),
                Vec3::from_slice(&c.body[..3]),
            )?;
            e.layouts.put_quat(
                &mut vm,
                &Value::ByRef(target("bodyRotation")),
                Quat::from_slice(&c.body[3..]),
            )?;
            let m = vm.new_array(
                TypeHandle::builtin(12),
                c.muscle.iter().copied().map(Value::F32).collect(),
            )?;
            vm.write_byref(&target("muscles"), Value::Object(m))?;
            let call = [handler.clone(), Value::ByRef(ManagedByRef::Boxed(obj))];
            let renamed = ids[9];
            let owner = e.world()?.owner(renamed)?;
            e.world()?.obj_mut(owner)?.name = "renamed-after-owned-binding".into();
            let before = {
                let w = e.world()?;
                ids.iter()
                    .map(|&id| packed(&w, id))
                    .collect::<R<Vec<_>>>()?
            };
            vm.invoke(setter.clone(), &call)
                .map_err(|e| anyhow::anyhow!("positive {rig}/{ci}: {e:#}"))?;
            let w = e.world()?;
            for (i, &id) in ids.iter().enumerate() {
                let actual = packed(&w, id)?;
                if let Some(want) = c.live[i] {
                    for (k, (expected, observed)) in want.into_iter().zip(actual).enumerate() {
                        if i == 0 || k >= 7 {
                            assert_eq!(actual[k], before[i][k], "{rig}/{ci}/{i} root/scale");
                        }
                        worst[profile] = worst[profile].max((observed - expected).abs());
                        assert!(
                            (observed - expected).abs() < 2.5e-5,
                            "{rig}/{ci}/{i}/{k}: {observed} vs {expected}"
                        );
                    }
                    if i != 0 {
                        rows[profile] += 1;
                    }
                } else {
                    assert_eq!(actual, before[i], "unbound {rig}/{ci}/{i}");
                }
            }
            assert_eq!(packed(&w, other_root)?, other_initial);
            drop(w);

            // Build a separate handler for each rejected profile, sharing the
            // verified target tree, and compare *all* transforms atomically.
            if (rig == 0 || fixture.tdof) && ci == 1 {
                let mut negative = Vec::new();
                let mut tdof = source.clone();
                props::set_field(&mut tdof, &format!("{HUMAN}.m_HasTDoF"), F::Int(2));
                negative.push(("invalid authored translation-degree flag", tdof));
                let mut altered = source.clone();
                let human = match props::field(&altered, HUMAN).and_then(super::fields) {
                    Some(f) => f.clone(),
                    None => anyhow::bail!("expected stock-derived original fields"),
                };
                let mut tree = field_array(&human, "m_Skeleton.data.m_Node")
                    .context("nodes")?
                    .to_vec();
                let role = fixture.roles[16] as usize;
                let F::Struct(row) = &mut tree[role] else {
                    anyhow::bail!("axes row")
                };
                props::set_field(row, "m_ParentId", F::Int(1));
                props::set_field(
                    &mut altered,
                    &format!("{HUMAN}.m_Skeleton.data.m_Node"),
                    F::Array(tree),
                );
                negative.push((
                    "unverified authored skeleton, role adjacency or axes",
                    altered,
                ));
                if fixture.tdof {
                    // This changes the spine's reference without altering
                    // any body twist pair, so it must fail the TDoF guard.
                    let mut altered = source.clone();
                    let mut tree = field_array(&human, "m_Skeleton.data.m_Node")
                        .context("nodes")?
                        .to_vec();
                    let F::Struct(spine) = &mut tree[fixture.roles[7] as usize] else {
                        anyhow::bail!("spine row");
                    };
                    props::set_field(spine, "m_ParentId", F::Int(0));
                    props::set_field(
                        &mut altered,
                        &format!("{HUMAN}.m_Skeleton.data.m_Node"),
                        F::Array(tree),
                    );
                    negative.push((
                        "missing or unsupported translation-degree reference",
                        altered,
                    ));
                }
                let mut altered = source.clone();
                let mut axes = field_array(&human, "m_Skeleton.data.m_AxesArray")
                    .context("axes")?
                    .to_vec();
                let F::Struct(row) = &mut axes[role] else {
                    anyhow::bail!("axes value")
                };
                props::set_field(row, "m_Type", F::Int(2));
                props::set_field(
                    &mut altered,
                    &format!("{HUMAN}.m_Skeleton.data.m_AxesArray"),
                    F::Array(axes),
                );
                negative.push((
                    "unverified authored skeleton, role adjacency or axes",
                    altered,
                ));
                let after = {
                    let w = e.world()?;
                    ids.iter()
                        .map(|&id| packed(&w, id))
                        .collect::<R<Vec<_>>>()?
                };
                // Original wrapper calls Init and rejects malformed length.
                let bad = vm.new_array(TypeHandle::builtin(12), vec![Value::F32(0.); 94])?;
                vm.write_byref(&target("muscles"), Value::Object(bad))?;
                let failure = vm
                    .invoke(setter.clone(), &call)
                    .expect_err("94-muscle pose should fail");
                assert!(format!("{failure:#}").contains("Bad array size"));
                vm.write_byref(&target("muscles"), Value::Object(m))?;
                for (negative_case, source) in negative {
                    let avatar = vm.new_object(&avatar_ty)?;
                    material::new_asset(&e, &mut vm, avatar, 90, "unsupported profile", source)?;
                    let h = Value::Object(vm.new_object(&handler_ty)?);
                    let root = e.world()?.wrapper(ids[0])?;
                    vm.invoke(
                        constructor.clone(),
                        &[h.clone(), Value::Object(avatar), root],
                    )?;
                    let error = vm
                        .invoke(setter.clone(), &[h, call[1].clone()])
                        .expect_err("unsupported profile must not silently apply");
                    assert!(
                        format!("{error:#}")
                            .contains(&format!("SetHumanPose unsupported: {negative_case}")),
                        "{negative_case}: {error:#}"
                    );
                    let w = e.world()?;
                    for (&id, previous) in ids.iter().zip(&after) {
                        assert_eq!(&packed(&w, id)?, previous, "{negative_case}");
                    }
                }
                let orig_key = vm
                    .get_field(call[0].as_object()?, "m_Ptr")?
                    .as_native_int()?;
                assert_eq!(e.animators()?.poses_2017[&orig_key].avatar, avatar_id);
            }
        }
    }
    eprintln!(
        "stock Unity 2017 forward SetHumanPose: {rows:?} live transform rows (ordinary, direct TDoF, linked TDoF), maximum component errors {worst:?}"
    );
    assert_eq!(rows, [288, 156, 321]);
    assert!(worst[0] < 5e-7 && worst[1] < 5e-6 && worst[2] < 1e-5);
    Ok(())
}
