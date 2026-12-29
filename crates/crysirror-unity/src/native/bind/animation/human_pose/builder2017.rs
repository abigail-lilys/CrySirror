// SPDX-License-Identifier: MPL-2.0
//! Unity 2017.4.24f1's authored direct-body AvatarBuilder, not a retargeted
//! fallback to the newer ABI. The source and live reference poses are distinct.
use super::*;
use lifetime2017::{GatheredLocal as Trs, avatar_bind_anatomy};
use std::collections::HashSet;

const FULL: &str = "m_Avatar.m_AvatarSkeleton.data";
const HUMAN: &str = "m_Avatar.m_Human.data";
const BODY: usize = 22;
const PARENT: [i32; BODY] = [
    -1, 0, 0, 1, 2, 3, 4, 0, 7, 8, 9, 10, 9, 9, 12, 13, 14, 15, 16, 17, 5, 6,
];
const REFERENCE: [i32; BODY] = [
    7, 3, 4, 5, 6, -1, -1, 8, 9, 10, 11, 10, 14, 15, 16, 17, 18, 19, 16, 17, 5, 6,
];

fn anatomical_reference(role: usize, map: &[i32; 25]) -> (i32, f32) {
    // 1E38F0's switch falls through the trunk in anatomical sequence.
    // The head chooses the first available of neck, chest, or spine.
    match role {
        5 | 6 => (-1, 0.),
        7..=10 => (
            (role + 1..=11)
                .find(|&r| map[r] >= 0)
                .map_or(-1, |r| r as i32),
            1.,
        ),
        11 if map[10] >= 0 => (10, -1.),
        11 if map[8] >= 0 => (8, -0.5),
        11 => (7, -0.25),
        18 | 19 => (REFERENCE[role], -0.5),
        20 | 21 => (REFERENCE[role], 0.5),
        _ => (REFERENCE[role], 1.),
    }
}

const DENSITY: [f32; 25] = [
    12., 10., 10., 4., 4., 0.8, 0.8, 2.5, 12., 12., 1., 4., 0.5, 0.5, 2., 2., 1.5, 1.5, 0.5, 0.5,
    0.2, 0.2, 0., 0., 0.,
];
const PARAMETER_NAMES: [&str; 7] = [
    "m_ArmTwist",
    "m_ForeArmTwist",
    "m_UpperLegTwist",
    "m_LegTwist",
    "m_ArmStretch",
    "m_LegStretch",
    "m_FeetSpacing",
];

#[derive(Clone, Copy)]
struct Profile {
    adjust: [f32; 4],
    guide: [f32; 3],
    min: [f32; 3],
    max: [f32; 3],
    sign: [f32; 3],
    axis: i8,
}

// UnityPlayer 1E3820 uses this per-role table (RVA 10EBAA0) in native
// anatomy order. The final joint frames are made from the authored geometry.
#[rustfmt::skip]
const PROFILE: [Profile; BODY] = [
    Profile { adjust: [0., 0., 0., 1.], guide: [-1., 0., 0.], min: [-40., -40., -40.], max: [40., 40., 40.], sign: [1., 1., 1.], axis: 0 },
    Profile { adjust: [-0.268, 0., 0., 1.], guide: [1., 0., 0.], min: [-60., -60., -90.], max: [60., 60., 50.], sign: [1., 1., 1.], axis: 0 },
    Profile { adjust: [-0.268, 0., 0., 1.], guide: [1., 0., 0.], min: [-60., -60., -90.], max: [60., 60., 50.], sign: [-1., -1., 1.], axis: 0 },
    Profile { adjust: [0.839, 0., 0., 1.], guide: [1., 0., 0.], min: [-90., 0., -80.], max: [90., 0., 80.], sign: [1., 1., -1.], axis: 0 },
    Profile { adjust: [0.839, 0., 0., 1.], guide: [1., 0., 0.], min: [-90., 0., -80.], max: [90., 0., 80.], sign: [-1., 1., -1.], axis: 0 },
    Profile { adjust: [0., 0., 0., 1.], guide: [1., 0., 0.], min: [0., -30., -50.], max: [0., 30., 50.], sign: [1., 1., 1.], axis: -2 },
    Profile { adjust: [0., 0., 0., 1.], guide: [1., 0., 0.], min: [0., -30., -50.], max: [0., 30., 50.], sign: [1., -1., 1.], axis: -2 },
    Profile { adjust: [0., 0., 0., 1.], guide: [-1., 0., 0.], min: [-40., -40., -40.], max: [40., 40., 40.], sign: [1., 1., 1.], axis: 0 },
    Profile { adjust: [0., 0., 0., 1.], guide: [-1., 0., 0.], min: [-40., -40., -40.], max: [40., 40., 40.], sign: [1., 1., 1.], axis: 0 },
    Profile { adjust: [0., 0., 0., 1.], guide: [-1., 0., 0.], min: [-20., -20., -20.], max: [20., 20., 20.], sign: [1., 1., 1.], axis: 0 },
    Profile { adjust: [0., 0., 0., 1.], guide: [-1., 0., 0.], min: [-40., -40., -40.], max: [40., 40., 40.], sign: [1., 1., 1.], axis: 0 },
    Profile { adjust: [0., 0., 0., 1.], guide: [-1., 0., 0.], min: [-40., -40., -40.], max: [40., 40., 40.], sign: [1., 1., 1.], axis: 2 },
    Profile { adjust: [0., 0., 0., 1.], guide: [0., 0., 1.], min: [0., -15., -15.], max: [0., 15., 30.], sign: [1., 1., -1.], axis: 0 },
    Profile { adjust: [0., 0., 0., 1.], guide: [0., 0., 1.], min: [0., -15., -15.], max: [0., 15., 30.], sign: [1., 1., 1.], axis: 0 },
    Profile { adjust: [0., 0.268, 0.364, 1.], guide: [0., 0., 1.], min: [-90., -100., -60.], max: [90., 100., 100.], sign: [1., 1., -1.], axis: 0 },
    Profile { adjust: [0., -0.268, -0.364, 1.], guide: [0., 0., 1.], min: [-90., -100., -60.], max: [90., 100., 100.], sign: [-1., 1., 1.], axis: 0 },
    Profile { adjust: [0., 0.839, 0., 1.], guide: [0., 1., 0.], min: [-90., 0., -80.], max: [90., 0., 80.], sign: [1., 1., -1.], axis: 0 },
    Profile { adjust: [0., -0.839, 0., 1.], guide: [0., 1., 0.], min: [-90., 0., -80.], max: [90., 0., 80.], sign: [-1., 1., 1.], axis: 0 },
    Profile { adjust: [0., 0., 0., 1.], guide: [0., 0., 1.], min: [0., -40., -80.], max: [0., 40., 80.], sign: [1., 1., -1.], axis: 0 },
    Profile { adjust: [0., 0., 0., 1.], guide: [0., 0., 1.], min: [0., -40., -80.], max: [0., 40., 80.], sign: [1., 1., 1.], axis: 0 },
    Profile { adjust: [0., 0., 0., 1.], guide: [1., 0., 0.], min: [0., 0., -50.], max: [0., 0., 50.], sign: [1., 1., 1.], axis: 3 },
    Profile { adjust: [0., 0., 0., 1.], guide: [1., 0., 0.], min: [0., 0., -50.], max: [0., 0., 50.], sign: [1., 1., 1.], axis: 3 },
];

fn unsupported(what: &str) -> crysirror_dotnet::clr::Error {
    host(format!("Unity 2017 BuildHumanAvatar unsupported: {what}"))
}

fn record<const N: usize>(fields: [(&str, F); N]) -> F {
    F::Struct(Fields(
        fields.into_iter().map(|(k, f)| (k.into(), f)).collect(),
    ))
}

fn vals<const N: usize>(v: [f32; N]) -> F {
    F::Floats(v.into())
}

fn trsf(v: Trs) -> F {
    record([
        ("t", vals(v.translation.to_array())),
        ("q", vals(v.rotation.to_array())),
        ("s", vals(v.scale.to_array())),
    ])
}

fn int(v: i32) -> F {
    F::Int(i64::from(v))
}

fn float(v: f32) -> F {
    F::Float(f64::from(v))
}

fn node(parent: i32, axis_id: i32) -> F {
    record([("m_ParentId", int(parent)), ("m_AxesId", int(axis_id))])
}

fn strings(vm: &Runtime, from: &Value, member_name: &str) -> R<String> {
    let a = member(vm, from, member_name)?;
    if a.is_null() {
        Ok(String::new())
    } else {
        text(vm, &a)
    }
}

fn check_trs(tr: Trs) -> bool {
    tr.translation.is_finite()
        && tr.scale.is_finite()
        && tr.scale.cmpgt(Vec3::ZERO).all()
        && (tr.rotation.length_squared() - 1.).abs() < 1e-4
}

fn neutral_hips(root: Trs, hips: Trs) -> Trs {
    Trs {
        translation: root.translation + root.rotation * (root.scale * hips.translation),
        rotation: root.rotation * hips.rotation,
        scale: root.scale * hips.scale,
    }
}

// 1EE860 selects a positive numerator from the dominant diagonal, then
// normalizes all four entries. Preserve its tie and quaternion-sign rules.
fn frame_quaternion(x: Vec3, y: Vec3, z: Vec3) -> Quat {
    let raw = if x.x >= 0. {
        let yz = y.y + z.z;
        if yz >= 0. {
            Quat::from_xyzw(y.z - z.y, z.x - x.z, x.y - y.x, 1. + x.x + yz)
        } else {
            Quat::from_xyzw(1. + x.x - yz, x.y + y.x, x.z + z.x, y.z - z.y)
        }
    } else {
        let yz = y.y - z.z;
        if yz >= 0. {
            Quat::from_xyzw(x.y + y.x, 1. - x.x + yz, y.z + z.y, z.x - x.z)
        } else {
            Quat::from_xyzw(x.z + z.x, y.z + z.y, 1. - x.x - yz, x.y - y.x)
        }
    };
    raw.normalize()
}

fn axes(
    role: usize,
    map: &[i32; 25],
    global: &[Trs],
    parents: &[i32],
    limits: Option<(Vec3, Vec3)>,
) -> R<F> {
    let p = PROFILE[role];
    let j = map[role] as usize;
    let here = global[j];
    let pr = global[parents[j] as usize];
    let guide = Vec3::from_array(p.guide);
    let (ref_role, factor) = anatomical_reference(role, map);
    let (direction, length) = if ref_role < 0 {
        // Feet: 1E3960/1E3982 read their height above the model floor.
        (Vec3::NEG_Y, here.translation.y.abs())
    } else {
        let d = (global[map[ref_role as usize] as usize].translation - here.translation) * factor;
        let len = d.length();
        if !len.is_finite() || len < 1e-5 || guide.cross(d).length_squared() < 1e-10 {
            return Err(unsupported("degenerate anatomical axis"));
        }
        (d / len, len * factor.abs())
    };
    let x = if p.axis == 0 {
        direction
    } else {
        [Vec3::X, Vec3::Y, Vec3::Z][p.axis.unsigned_abs() as usize - 1] * f32::from(p.axis.signum())
    };
    let y = guide
        .cross(x)
        .try_normalize()
        .ok_or_else(|| unsupported("invalid anatomical axis guide"))?;
    let q = frame_quaternion(x, y, x.cross(y));
    let pre = (pr.rotation.conjugate() * Quat::from_array(p.adjust).normalize() * q).normalize();
    let post = (here.rotation.conjugate() * q).normalize();
    let (lo, hi) = limits.unwrap_or((Vec3::from_array(p.min), Vec3::from_array(p.max)));
    let rad = std::f32::consts::PI / 180.;
    Ok(record([
        ("m_Type", int(1)),
        ("m_PreQ", vals(pre.to_array())),
        ("m_PostQ", vals(post.to_array())),
        ("m_Sgn", vals([p.sign[0], p.sign[1], p.sign[2], 0.])),
        (
            "m_Limit",
            record([
                ("m_Min", vals((lo * rad).extend(0.).to_array())),
                ("m_Max", vals((hi * rad).extend(0.).to_array())),
            ]),
        ),
        ("m_Length", float(length)),
    ]))
}

fn authored(e: &Engine, vm: &mut Runtime, root: i32, desc: &Value) -> R<Option<Fields>> {
    // Original 7C8580 validates the role map before it creates the Avatar payload.
    let roles = (0..h::BONES)
        .map(|i| h::bone_name(i).unwrap())
        .collect::<Vec<_>>();
    let mut named = vec![None; h::BONES];
    let mut limits = [None; BODY];
    let mut checked_names = HashSet::new();
    let rows = member(vm, desc, "human")?;
    for row in if rows.is_null() {
        vec![]
    } else {
        vm.array_values(&rows)?
    } {
        let role = strings(vm, &row, "m_HumanName")?;
        let name = strings(vm, &row, "m_BoneName")?;
        let Some(i) = roles.iter().position(|s| s == &role) else {
            return Err(unsupported("unrecognized human role name"));
        };
        if named[i].is_some() {
            return Ok(None);
        }
        if !checked_names.insert(name.clone()) {
            return Err(unsupported("reused hierarchy transform"));
        }
        named[i] = Some(name);
        if i < BODY {
            let lim = member(vm, &row, "limit")?;
            if member(vm, &lim, "m_UseDefaultValues")?.as_i32()? == 0 {
                let lo = e.layouts.vec3(vm, &member(vm, &lim, "m_Min")?)?;
                let hi = e.layouts.vec3(vm, &member(vm, &lim, "m_Max")?)?;
                let center = e.layouts.vec3(vm, &member(vm, &lim, "m_Center")?)?;
                let len = f32_arg(&member(vm, &lim, "m_AxisLength")?)?;
                if !lo.is_finite()
                    || !hi.is_finite()
                    || !lo.cmple(Vec3::ZERO).all()
                    || !hi.cmpge(Vec3::ZERO).all()
                    || center != Vec3::ZERO
                    || !len.is_finite()
                    || len < 0.
                {
                    return Err(unsupported("nonfinite or offset joint limits"));
                }
                limits[i] = Some((lo, hi));
            }
        }
    }
    if named
        .iter()
        .enumerate()
        .any(|(i, n)| n.is_none() && h::required(i))
    {
        return Ok(None);
    }
    if named[BODY..].iter().any(Option::is_some) {
        return Err(unsupported("face/finger roles"));
    }
    if member(vm, desc, "m_HasTranslationDoF")?.as_i32()? != 0 {
        return Err(unsupported("translation DoF rig"));
    }
    let rows = member(vm, desc, "skeleton")?;
    let mut description = HashMap::new();
    for row in if rows.is_null() {
        vec![]
    } else {
        vm.array_values(&rows)?
    } {
        if !strings(vm, &row, "parentName")?.is_empty() {
            return Err(unsupported("explicit authored parent names"));
        }
        let name = strings(vm, &row, "name")?;
        let tr = Trs {
            translation: e.layouts.vec3(vm, &member(vm, &row, "position")?)?,
            rotation: e.layouts.quat(vm, &member(vm, &row, "rotation")?)?,
            scale: e.layouts.vec3(vm, &member(vm, &row, "scale")?)?,
        };
        if !check_trs(tr) || description.insert(name, tr).is_some() {
            return Err(unsupported("invalid or ambiguous authored transforms"));
        }
    }

    let tree = tree(e, root)?;
    let mut node_by_name = HashMap::new();
    let mut id_by_tr = HashMap::new();
    let mut id_keys = HashSet::new();
    let mut keys = Vec::new();
    let mut parents = Vec::new();
    let mut bind = Vec::new();
    let mut live = Vec::new();
    {
        let w = e.world()?;
        if w.tr(root)?.parent.is_some() {
            return Err(unsupported("root has an external parent"));
        }
        // 7C3BF0 matches transforms by description name. Only unambiguous
        // authored hierarchies are supported by this branch.
        for (i, (id, name, path)) in tree.iter().enumerate() {
            let Some(rest) = description.get(name).copied() else {
                return Ok(None);
            };
            if node_by_name.insert(name, i).is_some() || name.contains('/') {
                return Err(unsupported("ambiguous authored hierarchy names"));
            }
            let key = crc32(path);
            if !id_keys.insert(key) {
                return Err(unsupported("colliding skeletal paths"));
            }
            keys.push(F::Int(i64::from(key)));
            let t = w.tr(*id)?;
            let parent = t
                .parent
                .and_then(|tr| id_by_tr.get(&tr).copied())
                .unwrap_or(-1);
            parents.push(parent);
            id_by_tr.insert(*id, i as i32);
            bind.push(rest);
            let v = Trs {
                translation: t.position,
                rotation: t.rotation,
                scale: t.scale,
            };
            if !check_trs(v) {
                return Err(unsupported("invalid live hierarchy transform"));
            }
            live.push(v);
        }
    }
    if description.len() != tree.len() {
        return Err(unsupported("unused authored transforms"));
    }
    let root_bind = bind[0];
    if root_bind.scale != Vec3::splat(root_bind.scale.x)
        || root_bind.rotation != Quat::IDENTITY
        || root_bind.translation != Vec3::ZERO
    {
        return Err(unsupported("nonuniform or transformed authored root"));
    }

    let mut role_by_source = vec![-1; tree.len()];
    let mut source_by_role = [None; BODY];
    for (i, name) in named.iter().take(BODY).enumerate() {
        let Some(name) = name else {
            continue;
        };
        let Some(&source) = node_by_name.get(name) else {
            return Ok(None);
        };
        if source == 0 {
            return Err(unsupported("human role uses the avatar root itself"));
        }
        role_by_source[source] = i as i32;
        source_by_role[i] = Some(source);
    }
    for (role, source) in source_by_role.iter().copied().enumerate() {
        let Some(source) = source else {
            continue;
        };
        let mut p = PARENT[role];
        while p >= 0 && source_by_role[p as usize].is_none() {
            p = PARENT[p as usize];
        }
        let expected = if p < 0 {
            0
        } else {
            source_by_role[p as usize].unwrap()
        };
        if parents[source] != expected as i32 {
            return Err(unsupported("nonadjacent body hierarchy"));
        }
    }

    let mut compact_to_source = vec![0];
    let mut source_to_compact = vec![-1; tree.len()];
    let mut map = [-1; 25];
    let mut compact_parents = vec![-1];
    let mut compact_pose = vec![Trs::default()];
    source_to_compact[0] = 0;
    for i in 1..tree.len() {
        let role = role_by_source[i];
        if role < 0 {
            continue;
        }
        let j = compact_to_source.len() as i32;
        source_to_compact[i] = j;
        compact_to_source.push(i);
        map[role as usize] = j;
        compact_parents.push(source_to_compact[parents[i] as usize]);
        compact_pose.push(if role == 0 {
            neutral_hips(root_bind, bind[i])
        } else {
            bind[i]
        });
    }

    // 1DB780 initializes normalized authored masses; the following
    // 1DE500 (before the body frame calculation) transfers missing-role
    // mass in this order. Missing neck/shoulders belong to UpperChest
    // even if UpperChest will itself be transferred to Chest or Spine.
    let total = DENSITY.iter().sum::<f32>();
    let mut mass = DENSITY.map(|m| m / total);
    for (from, to) in [(10, 9), (12, 9), (13, 9), (9, 8), (8, 7), (20, 5), (21, 6)] {
        if map[from] < 0 {
            mass[to] += mass[from];
            mass[from] = 0.;
        }
    }
    let (global, center, rotation) =
        avatar_bind_anatomy(&compact_pose, &compact_parents, &map, &mass)
            .ok_or_else(|| unsupported("invalid anatomical reference frame"))?;
    if !center.is_finite() || center.y <= 0. {
        return Err(unsupported("nonpositive anatomical reference scale"));
    }
    let mut params = [0.; PARAMETER_NAMES.len()];
    for (name, out) in PARAMETER_NAMES.iter().zip(&mut params) {
        *out = f32_arg(&member(vm, desc, name)?)?;
        if !out.is_finite() || !(0. ..=1.).contains(out) {
            return Err(unsupported("out-of-profile avatar parameter"));
        }
    }

    let mut axis_records = vec![F::Struct(Fields::default()); compact_to_source.len() - 1];
    for (i, &j) in map.iter().take(BODY).enumerate() {
        if j < 0 {
            continue;
        }
        axis_records[j as usize - 1] = axes(i, &map, &global, &compact_parents, limits[i])?;
    }
    let mut f = Fields::default();
    let mut put = |path: &str, val| props::set_field(&mut f, path, val);
    put(
        "m_TOS",
        F::Array(
            tree.iter()
                .zip(&keys)
                .map(|((_, _, path), key)| {
                    record([("first", key.clone()), ("second", F::String(path.clone()))])
                })
                .collect(),
        ),
    );
    put(&format!("{FULL}.m_ID"), F::Array(keys.clone()));
    put(
        &format!("{FULL}.m_Node"),
        F::Array(parents.into_iter().map(|p| node(p, -1)).collect()),
    );
    put(
        "m_Avatar.m_AvatarSkeletonPose.data.m_X",
        F::Array(bind.into_iter().map(trsf).collect()),
    );
    put(
        "m_Avatar.m_DefaultPose.data.m_X",
        F::Array(live.into_iter().map(trsf).collect()),
    );
    put(
        "m_Avatar.m_SkeletonNameIDArray",
        F::Array(
            tree.iter()
                .map(|(_, name, path)| {
                    F::Int(i64::from(crc32(if path.is_empty() { "" } else { name })))
                })
                .collect(),
        ),
    );
    put("m_Avatar.m_RootMotionBoneIndex", int(-1));
    put("m_Avatar.m_RootMotionBoneX", trsf(Trs::default()));
    put(
        "m_Avatar.m_HumanSkeletonReverseIndexArray",
        F::Array(source_to_compact.into_iter().map(int).collect()),
    );
    put(
        "m_Avatar.m_HumanSkeletonIndexArray",
        F::Array(compact_to_source.iter().map(|&i| int(i as i32)).collect()),
    );
    put(
        &format!("{HUMAN}.m_Skeleton.data.m_ID"),
        F::Array(compact_to_source.iter().map(|&i| keys[i].clone()).collect()),
    );
    put(
        &format!("{HUMAN}.m_Skeleton.data.m_Node"),
        F::Array(
            compact_parents
                .into_iter()
                .enumerate()
                .map(|(j, p)| node(p, j as i32 - 1))
                .collect(),
        ),
    );
    put(
        &format!("{HUMAN}.m_Skeleton.data.m_AxesArray"),
        F::Array(axis_records),
    );
    put(
        &format!("{HUMAN}.m_SkeletonPose.data.m_X"),
        F::Array(compact_pose.into_iter().map(trsf).collect()),
    );
    put(
        &format!("{HUMAN}.m_HumanBoneIndex"),
        F::Array(map.into_iter().map(int).collect()),
    );
    put(
        &format!("{HUMAN}.m_HumanBoneMass"),
        F::Array(mass.into_iter().map(float).collect()),
    );
    put(
        &format!("{HUMAN}.m_RootX"),
        trsf(Trs {
            translation: center,
            rotation,
            scale: Vec3::ONE,
        }),
    );
    put(&format!("{HUMAN}.m_Scale"), float(center.y));
    for (name, val) in PARAMETER_NAMES.iter().zip(params) {
        put(&format!("{HUMAN}.{name}"), float(val));
    }
    for name in ["m_HasTDoF", "m_HasLeftHand", "m_HasRightHand"] {
        put(&format!("{HUMAN}.{name}"), F::Bool(false));
    }
    Ok(Some(f))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.unity_version == "2017.4.24f1" || e.unity_version.starts_with("5.") {
        on(
            vm,
            e,
            "UnityEngine.AvatarBuilder",
            &["INTERNAL_CALL_BuildHumanAvatarMono"],
            2,
            true,
            |e, vm, a| {
                let root = {
                    let w = e.world()?;
                    let go = w.id(&a[0])?;
                    w.transform_of(go)?
                };
                let fields = authored(e, vm, root, &a[1])?.unwrap_or_default();
                let o = vm.new_object(&e.managed_type(vm, "UnityEngine.Avatar")?)?;
                material::new_asset(e, vm, o, 90, "", fields)?;
                Ok(Some(Value::Object(o)))
            },
        );
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod builder2017_tests;
