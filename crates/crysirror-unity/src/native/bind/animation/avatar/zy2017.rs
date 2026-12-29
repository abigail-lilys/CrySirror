// SPDX-License-Identifier: MPL-2.0
//! Basis-dependent 2017.4 Mecanim roll quaternion.
use super::*;
use crate::native::host;
use std::f32::consts::{PI, TAU};

fn array_at<'a>(
    fields: &'a managed::Fields,
    path: &str,
    index: usize,
) -> Option<&'a managed::Value> {
    let Some(managed::Value::Array(values)) = props::field(fields, path) else {
        return None;
    };
    values.get(index)
}

fn signed_index(value: Option<&managed::Value>) -> Option<usize> {
    let Some(managed::Value::Int(i)) = value else {
        return None;
    };
    usize::try_from(*i).ok()
}

fn axes(fields: &managed::Fields, mono_bone: i32) -> Option<&managed::Fields> {
    let (index, mapping) = match crate::humanoid::from_mono(mono_bone)? {
        i @ 0..=24 => (i, "m_Avatar.m_Human.data.m_HumanBoneIndex"),
        i @ 25..=39 => (
            i - 25,
            "m_Avatar.m_Human.data.m_LeftHand.data.m_HandBoneIndex",
        ),
        i => (
            i - 40,
            "m_Avatar.m_Human.data.m_RightHand.data.m_HandBoneIndex",
        ),
    };
    let node = signed_index(array_at(fields, mapping, index))?;
    let Some(managed::Value::Struct(node)) =
        array_at(fields, "m_Avatar.m_Human.data.m_Skeleton.data.m_Node", node)
    else {
        return None;
    };
    let axes = signed_index(node.get("m_AxesId"))?;
    let Some(managed::Value::Struct(axes)) = array_at(
        fields,
        "m_Avatar.m_Human.data.m_Skeleton.data.m_AxesArray",
        axes,
    ) else {
        return None;
    };
    Some(axes)
}

fn vector(a: &managed::Fields, property: &str) -> R<Vec3> {
    let v = props::floats(props::field(a, property), 3)
        .ok_or_else(|| host(format!("Unity 2017 avatar axes missing {property}")))?;
    Ok(Vec3::from_slice(&v))
}

fn roll(value: Vec3, min: Vec3, max: Vec3, sign: Vec3) -> Quat {
    let [x, y, z] = std::array::from_fn(|axis| {
        let u = value[axis];
        let limit = if u < 0.0 { min[axis] } else { max[axis] };
        let angle = if (u < 0.0 && limit < 0.0) || (u >= 0.0 && limit > 0.0) {
            u.abs() * limit
        } else if limit == 0.0 {
            0.0
        } else {
            u
        };
        let angle = (angle + PI).rem_euclid(TAU) - PI;
        let half_limit = f32::from_bits(0x3fc90fd3); // native 7CC440 tangent guard
        let value = (angle * 0.5).clamp(-half_limit, half_limit).tan();
        value * 1.0f32.copysign(sign[axis])
    });

    // Retail 7C6810–7C6847 maps tangent coordinates to the roll/swing
    // quaternion. It is not a ZYX Euler rotation nor a PostQ multiplication.
    let q = Quat::from_xyzw(x, y + x * z, z - x * y, 1.0);
    if q.is_finite() && q.length_squared().is_finite() {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

fn rotation(a: &managed::Fields, property: &str) -> R<Quat> {
    let v = props::floats(props::field(a, property), 4)
        .ok_or_else(|| host(format!("Unity 2017 avatar axes missing {property}")))?;
    Ok(Quat::from_slice(&v))
}

fn signed_joint_limit(value: f32, neg: f32, pos: f32, inverse: bool) -> f32 {
    let limit = if value < 0.0 { neg } else { pos };
    if (value < 0.0 && limit < 0.0) || (value >= 0.0 && limit > 0.0) {
        if inverse {
            value / limit.abs()
        } else {
            value.abs() * limit
        }
    } else if limit == 0.0 {
        0.0
    } else {
        value
    }
}

fn post(
    subtype: i32,
    parent: Quat,
    child: Quat,
    pre: Quat,
    post: Quat,
    min: Vec3,
    max: Vec3,
    sign: Vec3,
) -> Quat {
    // 7C6330 normalizes the relative rotation before passing it to 1E7540.
    // 1DBAD0 switches it to the joint's authored basis and normalizes again.
    let relative = (parent.conjugate() * child).normalize();
    let q = (pre.conjugate() * (relative * post)).normalize();
    let [x, y, z, w] = q.to_array();
    let (y, z) = if subtype == 3 {
        // 1E9FA0 is the order-0 Euler path. At a singularity it assigns
        // the remaining turn to X and leaves Z at zero. Our caller drops X.
        let sy = 2.0 * (w * y - z * x);
        let az = if sy * sy < 0.999_995_95 {
            (2.0 * (w * z + x * y)).atan2((x * x + w * w - y * y) - z * z)
        } else {
            0.0
        };
        (sy.clamp(-1.0, 1.0).asin(), az)
    } else {
        let (x, y, z) = (x / w, y / w, z / w);
        let (y, z) = match subtype {
            1 => ((y - x * z) / (1.0 + x * x), (z + x * y) / (1.0 + x * x)),
            2 => ((y + x * z) / (1.0 + x * x), (z - x * y) / (1.0 + x * x)),
            _ => (y, z),
        };
        (
            2.0 * (y * 1.0f32.copysign(sign.y)).atan(),
            2.0 * (z * 1.0f32.copysign(sign.z)).atan(),
        )
    };
    let y = signed_joint_limit(y, min.y, max.y, true);
    let z = signed_joint_limit(z, min.z, max.z, true);
    // 7C6525 replaces just the normalized X coordinate with zero.
    let swing = if subtype == 3 {
        // Unlike the other three paths, mode 3 composes the normalized
        // coordinates directly as angles, with no rescaling or sign XOR.
        Quat::from_rotation_z(z) * Quat::from_rotation_y(y)
    } else {
        let tangent = |v: f32, lo, hi, s| {
            let a = signed_joint_limit(v, lo, hi, false);
            let limit = f32::from_bits(0x3fc90fd3);
            let shifted = a.abs() + PI;
            let wrapped = (shifted - (shifted / TAU).trunc() * TAU) - PI;
            let h = f32::from_bits(wrapped.to_bits() ^ (a.to_bits() & 0x8000_0000)) * 0.5;
            h.clamp(-limit, limit).tan() * 1.0f32.copysign(s)
        };
        let y = tangent(y, min.y, max.y, sign.y);
        let z = tangent(z, min.z, max.z, sign.z);
        Quat::from_xyzw(0.0, y, z, 1.0).normalize()
    };
    // 1DBC10 switches back to the authored basis before 7C652A applies
    // PostQ and the parent. Keep native normalization at the basis change.
    let local = (pre * (swing * post.conjugate())).normalize();
    let world = parent * (local * post);
    let norm = world.length_squared();
    if norm > 1e-30 {
        world.normalize()
    } else {
        Quat::IDENTITY
    }
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let five = e.unity_version.starts_with("5.");
    let early = e.unity_version.starts_with("4.")
        || (five && matches!(e.unity_version.split('.').nth(1), Some("0" | "1" | "2")));
    if !early && !five && e.unity_version != "2017.4.24f1" {
        return;
    }
    on(
        vm,
        e,
        "UnityEngine.Avatar",
        &["INTERNAL_CALL_GetZYRoll"],
        if early { 3 } else { 4 },
        true,
        move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let (fields, _) = props::component_fields(e, id)?;
            let q = if let Some(axes) = axes(&fields, a[1].as_i32()?) {
                roll(
                    e.layouts.vec3(vm, &a[2])?,
                    vector(axes, "m_Limit.m_Min")?,
                    vector(axes, "m_Limit.m_Max")?,
                    vector(axes, "m_Sgn")?,
                )
            } else {
                Quat::IDENTITY
            };
            if early { return Ok(Some(e.layouts.new_quat(vm, q)?)); }
            e.layouts.put_quat(vm, &a[3], q)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        "UnityEngine.Avatar",
        &["INTERNAL_CALL_GetZYPostQ"],
        if early { 4 } else { 5 },
        true,
        move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let (fields, _) = props::component_fields(e, id)?;
            let q = if let Some(axes) = axes(&fields, a[1].as_i32()?) {
                let Some(managed::Value::Int(subtype)) = props::field(axes, "m_Type") else {
                    return Err(host("Unity 2017 avatar axes missing m_Type"));
                };
                post(
                    *subtype as i32,
                    e.layouts.quat(vm, &a[2])?,
                    e.layouts.quat(vm, &a[3])?,
                    rotation(axes, "m_PreQ")?,
                    rotation(axes, "m_PostQ")?,
                    vector(axes, "m_Limit.m_Min")?,
                    vector(axes, "m_Limit.m_Max")?,
                    vector(axes, "m_Sgn")?,
                )
            } else {
                Quat::IDENTITY
            };
            if early { return Ok(Some(e.layouts.new_quat(vm, q)?)); }
            e.layouts.put_quat(vm, &a[4], q)?;
            Ok(None)
        },
    );
}

#[cfg(test)]
#[test]
#[ignore = "Requires retail UNITY_MODULES_2017 and UNITY_LEGACY_HUMANOID_ROLL output"]
fn ec2017_human_avatar_roll_matches_retail() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use anyhow::Context;
    use managed::{Fields, Value as Data};
    use std::{collections::HashMap, env, fs, path::PathBuf};

    const LIMITS: [([f32; 3], [f32; 3]); 5] = [
        ([-1.0, -1.0, -1.0], [1.0, 1.0, 1.0]),
        ([-0.3, -0.6, -0.8], [0.7, 0.4, 0.2]),
        ([-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
        ([0.0; 3], [0.0; 3]),
        ([-0.35, -2.3, 0.2], [0.7, -0.5, 0.9]),
    ];
    const SIGNS: [[f32; 3]; 3] = [[1.0, 1.0, 1.0], [-1.0, 1.0, -1.0], [-2.0, 0.0, 0.25]];
    const VALUES: [[f32; 3]; 10] = [
        [0.0; 3],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.2, 0.3, 0.4],
        [-0.5, 0.8, -0.3],
        [-0.3, -0.6, -0.9],
        [1.0; 3],
        [-1.0; 3],
        [2.0, -2.2, 3.3],
    ];
    let dir = PathBuf::from(env::var_os("UNITY_MODULES_2017").context("UNITY_MODULES_2017")?);
    let reference = fs::read_to_string(
        env::var_os("UNITY_LEGACY_HUMANOID_ROLL").context("UNITY_LEGACY_HUMANOID_ROLL")?,
    )?;
    let mut vm = Runtime::with_game_config(Default::default());
    let module = vm.load_assembly(&fs::read(dir.join("UnityEngine.AnimationModule.dll"))?)?;
    vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine("2017.4.24f1", [640, 480]);
    bind::install(&mut vm, &e);
    let avatar = vm.find_type(module, "UnityEngine.Avatar")?;
    let method = vm.find_method(module, "UnityEngine.Avatar", "GetZYRoll", 2)?;
    let mut assets = HashMap::new();
    let mut cases = 0;
    for line in reference.lines() {
        let row: Vec<_> = line.split_whitespace().collect();
        let [i, j, k, x, y, z, w] = row.as_slice() else {
            anyhow::bail!("bad retail Roll row: {line}");
        };
        let (i, j, k): (usize, usize, usize) = (i.parse()?, j.parse()?, k.parse()?);
        let expected: [f32; 4] = [x.parse()?, y.parse()?, z.parse()?, w.parse()?];
        let object = if let Some(&object) = assets.get(&(i, j)) {
            object
        } else {
            let mut f = Fields::default();
            let mut bones = vec![Data::Int(-1); 25];
            bones[0] = Data::Int(0);
            bones[9] = Data::Int(0);
            let mut left = vec![Data::Int(-1); 15];
            left[0] = Data::Int(0);
            let mut right = vec![Data::Int(-1); 15];
            right[14] = Data::Int(0);
            props::set_field(
                &mut f,
                "m_Avatar.m_Human.data.m_HumanBoneIndex",
                Data::Array(bones),
            );
            props::set_field(
                &mut f,
                "m_Avatar.m_Human.data.m_LeftHand.data.m_HandBoneIndex",
                Data::Array(left),
            );
            props::set_field(
                &mut f,
                "m_Avatar.m_Human.data.m_RightHand.data.m_HandBoneIndex",
                Data::Array(right),
            );
            let node = Fields(vec![("m_AxesId".into(), Data::Int(0))]);
            props::set_field(
                &mut f,
                "m_Avatar.m_Human.data.m_Skeleton.data.m_Node",
                Data::Array(vec![Data::Struct(node)]),
            );
            let mut axes = Fields::default();
            props::set_field(
                &mut axes,
                "m_Limit.m_Min",
                Data::Floats(LIMITS[i].0.to_vec()),
            );
            props::set_field(
                &mut axes,
                "m_Limit.m_Max",
                Data::Floats(LIMITS[i].1.to_vec()),
            );
            props::set_field(&mut axes, "m_Sgn", Data::Floats(SIGNS[j].to_vec()));
            // Unrelated to roll math, even if different from identity.
            props::set_field(&mut axes, "m_PostQ", Data::Floats(vec![1.0, 0.0, 0.0, 0.0]));
            props::set_field(
                &mut f,
                "m_Avatar.m_Human.data.m_Skeleton.data.m_AxesArray",
                Data::Array(vec![Data::Struct(axes)]),
            );
            let object = vm.new_object(&avatar)?;
            crate::native::bind::material::new_asset(&e, &mut vm, object, 90, "Roll fixture", f)?;
            assets.insert((i, j), object);
            object
        };
        for bone in [0, 54, 24, 53, 1] {
            let uvw = e.layouts.make(&mut vm, "UnityEngine.Vector3", &VALUES[k])?;
            let value = vm
                .invoke(
                    method.clone(),
                    &[Value::Object(object), Value::I32(bone), uvw],
                )?
                .context("Roll should return a Quaternion")?;
            let q = e.layouts.quat(&mut vm, &value)?.to_array();
            let expected = if bone == 1 {
                [0.0, 0.0, 0.0, 1.0]
            } else {
                expected
            };
            assert!(
                q.into_iter()
                    .zip(expected)
                    .all(|(actual, reference)| (actual - reference).abs() <= 2e-6),
                "bone {bone}, native row {line}: {q:?}"
            );
        }
        cases += 1;
    }
    assert_eq!(cases, 150);
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "Requires retail UNITY_MODULES_2017 and UNITY_LEGACY_HUMANOID_POST output"]
fn ec2017_human_avatar_post_matches_retail() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use anyhow::Context;
    use managed::{Fields, Value as Data};
    use std::{env, fs, path::PathBuf};

    const LIMITS: [([f32; 3], [f32; 3]); 5] = [
        ([-1.0, -1.0, -1.0], [1.0, 1.0, 1.0]),
        ([-0.3, -0.6, -0.8], [0.7, 0.4, 0.2]),
        ([-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
        ([0.0; 3], [0.0; 3]),
        ([-0.35, -2.3, 0.2], [0.7, -0.5, 0.9]),
    ];
    const SIGNS: [[f32; 3]; 3] = [[1.0, 1.0, 1.0], [-1.0, 1.0, -1.0], [-2.0, 0.0, 0.25]];
    let dir = PathBuf::from(env::var_os("UNITY_MODULES_2017").context("UNITY_MODULES_2017")?);
    let reference = fs::read_to_string(
        env::var_os("UNITY_LEGACY_HUMANOID_POST").context("UNITY_LEGACY_HUMANOID_POST")?,
    )?;
    let mut vm = Runtime::with_game_config(Default::default());
    let module = vm.load_assembly(&fs::read(dir.join("UnityEngine.AnimationModule.dll"))?)?;
    vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine("2017.4.24f1", [640, 480]);
    bind::install(&mut vm, &e);
    let avatar = vm.find_type(module, "UnityEngine.Avatar")?;
    let method = vm.find_method(module, "UnityEngine.Avatar", "GetZYPostQ", 3)?;
    let mut cases = 0;
    for line in reference.lines() {
        let row: Vec<_> = line.split_whitespace().collect();
        anyhow::ensure!(row.len() == 24, "bad retail PostQ row: {line}");
        let (t, i, j): (i64, usize, usize) = (row[0].parse()?, row[1].parse()?, row[2].parse()?);
        let q = |offset: usize| -> anyhow::Result<[f32; 4]> {
            Ok([
                row[offset].parse()?,
                row[offset + 1].parse()?,
                row[offset + 2].parse()?,
                row[offset + 3].parse()?,
            ])
        };
        let expected = q(4)?;
        let object = {
            let mut f = Fields::default();
            let mut bones = vec![Data::Int(-1); 25];
            bones[0] = Data::Int(0);
            bones[9] = Data::Int(0);
            let mut left = vec![Data::Int(-1); 15];
            left[0] = Data::Int(0);
            let mut right = vec![Data::Int(-1); 15];
            right[14] = Data::Int(0);
            props::set_field(
                &mut f,
                "m_Avatar.m_Human.data.m_HumanBoneIndex",
                Data::Array(bones),
            );
            props::set_field(
                &mut f,
                "m_Avatar.m_Human.data.m_LeftHand.data.m_HandBoneIndex",
                Data::Array(left),
            );
            props::set_field(
                &mut f,
                "m_Avatar.m_Human.data.m_RightHand.data.m_HandBoneIndex",
                Data::Array(right),
            );
            let node = Fields(vec![("m_AxesId".into(), Data::Int(0))]);
            props::set_field(
                &mut f,
                "m_Avatar.m_Human.data.m_Skeleton.data.m_Node",
                Data::Array(vec![Data::Struct(node)]),
            );
            let mut axes = Fields::default();
            props::set_field(
                &mut axes,
                "m_Limit.m_Min",
                Data::Floats(LIMITS[i].0.to_vec()),
            );
            props::set_field(
                &mut axes,
                "m_Limit.m_Max",
                Data::Floats(LIMITS[i].1.to_vec()),
            );
            props::set_field(&mut axes, "m_Sgn", Data::Floats(SIGNS[j].to_vec()));
            props::set_field(&mut axes, "m_Type", Data::Int(t));
            props::set_field(&mut axes, "m_PreQ", Data::Floats(q(8)?.to_vec()));
            props::set_field(&mut axes, "m_PostQ", Data::Floats(q(12)?.to_vec()));
            props::set_field(
                &mut f,
                "m_Avatar.m_Human.data.m_Skeleton.data.m_AxesArray",
                Data::Array(vec![Data::Struct(axes)]),
            );
            let object = vm.new_object(&avatar)?;
            crate::native::bind::material::new_asset(&e, &mut vm, object, 90, "PostQ fixture", f)?;
            object
        };
        for bone in [0, 54, 24, 53, 1] {
            let parent = e.layouts.make(&mut vm, "UnityEngine.Quaternion", &q(16)?)?;
            let child = e.layouts.make(&mut vm, "UnityEngine.Quaternion", &q(20)?)?;
            let value = vm
                .invoke(
                    method.clone(),
                    &[Value::Object(object), Value::I32(bone), parent, child],
                )?
                .context("PostQ should return a Quaternion")?;
            let q = e.layouts.quat(&mut vm, &value)?.to_array();
            let expected = if bone == 1 {
                [0.0, 0.0, 0.0, 1.0]
            } else {
                expected
            };
            assert!(
                q.into_iter()
                    .zip(expected)
                    .all(|(actual, reference)| (actual - reference).abs() <= 7e-6),
                "bone {bone}, native row {line}: {q:?}"
            );
        }
        cases += 1;
    }
    assert_eq!(cases, 1320);
    Ok(())
}
