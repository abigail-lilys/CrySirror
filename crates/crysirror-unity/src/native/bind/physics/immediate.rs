// SPDX-License-Identifier: MPL-2.0
//! ImmediatePhysics works on caller-owned arrays, independently of the active physics scene.
use super::batch::{length, scalar, vec, word};
use super::*;
use glam::Quat;

const OWNER: &str = "UnityEngine.LowLevelPhysics.ImmediatePhysics";
const GENERATE: &str = "GenerateContacts_Native";
const TRANSFORM: usize = 28;
const CONTACT: usize = 64;

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Ok(ty) = e.managed_type(vm, "UnityEngine.LowLevelPhysics.GeometryHolder") else {
        return;
    };
    #[cfg(test)]
    super::super::inventory::accessor(
        vm,
        ty.assembly,
        OWNER,
        GENERATE,
        10,
        true,
        "primitive-geometry",
    );
    on(vm, e, OWNER, &[GENERATE], 10, true, move |_, vm, a| {
        let stride = vm
            .unmanaged_size(&ty)?
            .filter(|n| (16..=256).contains(n))
            .ok_or_else(|| host("invalid GeometryHolder layout"))?;
        generate(vm, a, stride)
    });
}

struct Body {
    shape: Shape,
    pose: Pose,
}

fn body(g: &[u8], t: &[u8]) -> R<Body> {
    let mut rotation = Quat::from_xyzw(scalar(t, 0), scalar(t, 4), scalar(t, 8), scalar(t, 12));
    let translation = vec(t, 16);
    if !translation.is_finite() || !rotation.is_normalized() {
        return Err(host("invalid ImmediateTransform"));
    }
    let shape = match word(g, 0) {
        0 => Shape::Ball {
            radius: scalar(g, 4),
        },
        2 => {
            // PhysX capsules extend along local X, ShapeQuery capsules along Y.
            rotation *= Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2);
            Shape::Capsule {
                radius: scalar(g, 4),
                half_height: scalar(g, 8),
            }
        }
        3 => Shape::Cuboid {
            half_extents: vec(g, 4),
        },
        tag => {
            return Err(host(format!(
                "ImmediatePhysics: unsupported geometry {tag}"
            )));
        }
    };
    shape.validate().map_err(anyhow_err)?;
    Ok(Body {
        shape,
        pose: Pose {
            translation,
            rotation,
        },
    })
}

fn generate(vm: &mut Runtime, a: &[Value], stride: usize) -> R<Option<Value>> {
    let pairs = length(&a[4])?;
    let capacity = length(&a[6])?;
    let distance = f32_arg(&a[9])?;
    if length(&a[8])? < pairs || !(distance.is_finite() && distance > 0.) {
        return Err(host("invalid ImmediatePhysics count or distance"));
    }
    if pairs == 0 {
        return Ok(Some(Value::I32(0)));
    }
    let mut ptr = [0; 4];
    for (i, sz) in [stride, stride, TRANSFORM, TRANSFORM]
        .into_iter()
        .enumerate()
    {
        ptr[i] = a[i].as_native_int()? as usize;
        vm.check_guest_range(ptr[i], pairs * sz)?;
    }
    let out = a[5].as_native_int()? as usize;
    let counts = a[7].as_native_int()? as usize;
    vm.check_guest_range(counts, pairs * 4)?;
    if capacity > 0 {
        vm.check_guest_range(out, capacity * CONTACT)?
    }
    // A late invalid pair must not leak a partially written batch. Bound
    // working storage by the validated output, not a worst-case manifold count.
    let mut bytes = Vec::new();
    let mut nums = Vec::with_capacity(pairs * 4);
    for i in 0..pairs {
        let mut read = |j: usize| {
            body(
                &vm.read_native(ptr[j] + i * stride, 16)?,
                &vm.read_native(ptr[j + 2] + i * TRANSFORM, TRANSFORM)?,
            )
        };
        let first = read(0)?;
        let second = read(1)?;
        let start = bytes.len();
        let mut full = false;
        contacts(&first, &second, distance, |point, normal, gap| {
            if bytes.len() / CONTACT >= capacity {
                full = true;
                return;
            }
            let mut record = [0u8; CONTACT];
            for (offset, v) in [(0, normal), (16, point)] {
                for (w, x) in record[offset..offset + 12]
                    .chunks_exact_mut(4)
                    .zip(v.to_array())
                {
                    w.copy_from_slice(&x.to_le_bytes());
                }
            }
            record[12..16].copy_from_slice(&gap.to_le_bytes());
            record[28..32].copy_from_slice(&f32::MAX.to_le_bytes());
            record[52..56].copy_from_slice(&u32::MAX.to_le_bytes());
            bytes.extend_from_slice(&record);
        })?;
        if full {
            return Err(host("ImmediatePhysics contact buffer too small"));
        }
        nums.extend_from_slice(&(((bytes.len() - start) / CONTACT) as i32).to_le_bytes());
    }
    if !bytes.is_empty() {
        vm.write_native(out, &bytes)?
    }
    vm.write_native(counts, &nums)?;
    Ok(Some(Value::I32((bytes.len() / CONTACT) as i32)))
}

// The reference primitive algorithms use different surface witnesses per
// pair. Contact normals always point from the second shape toward the first.
fn contacts(a: &Body, b: &Body, distance: f32, mut emit: impl FnMut(Vec3, Vec3, f32)) -> R<()> {
    let (sphere, other, sign) = if matches!(a.shape, Shape::Ball { .. }) {
        (a, b, 1.)
    } else {
        (b, a, -1.)
    };
    if let Shape::Ball { radius } = sphere.shape {
        let p = sphere.pose.translation;
        let d = p - other.pose.translation;
        let q = other.pose.rotation;
        let (point, normal, gap) = match other.shape {
            Shape::Ball { radius: r } => {
                let n = d.try_normalize().unwrap_or(Vec3::X);
                let gap = d.length() - radius - r;
                (p - n * (radius + gap * 0.5), n, gap)
            }
            Shape::Cuboid { half_extents: h } => {
                let local = q.conjugate() * d;
                let closest = local.clamp(-h, h);
                let diff = local - closest;
                if let Some(n) = diff.try_normalize() {
                    (
                        other.pose.translation + q * closest,
                        q * n,
                        diff.length() - radius,
                    )
                } else {
                    let depth = h - local.abs();
                    let k = if depth.x <= depth.y && depth.x <= depth.z {
                        0
                    } else if depth.y <= depth.z {
                        1
                    } else {
                        2
                    };
                    let mut n = Vec3::ZERO;
                    n[k] = if local[k] < 0. { -1. } else { 1. };
                    (p, q * n, -radius - depth[k])
                }
            }
            Shape::Capsule {
                radius: r,
                half_height: h,
            } => {
                let axis = q * Vec3::Y;
                let diff = d - axis * d.dot(axis).clamp(-h, h);
                let n = diff.try_normalize().unwrap_or(Vec3::X);
                (p - n * radius, n, diff.length() - radius - r)
            }
            _ => return Err(host("unsupported ImmediatePhysics primitive")),
        };
        if gap < distance {
            emit(point, normal * sign, gap)
        }
    } else {
        let first = ShapeQuery::new(&a.shape, a.pose).map_err(anyhow_err)?;
        let second = ShapeQuery::new(&b.shape, b.pose).map_err(anyhow_err)?;
        first
            .contact_patch(&second, distance, |p1, p2, n, gap| {
                let point = match (&a.shape, &b.shape) {
                    (Shape::Capsule { .. }, _) => p1,
                    (_, Shape::Capsule { .. }) => p2,
                    _ => (p1 + p2) * 0.5,
                };
                emit(point, n, gap)
            })
            .map_err(anyhow_err)?;
    }
    Ok(())
}

#[test]
#[ignore = "original 2023.2+ UnityEngine.PhysicsModule"]
fn original_immediate_contacts() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use std::{env, fs, path::PathBuf};
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.CoreModule",
    ] {
        let path = dir.join(format!("{name}.dll"));
        if path.exists() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let ph = vm.load_assembly(&fs::read(dir.join("UnityEngine.PhysicsModule.dll"))?)?;
    let e = session::empty_engine_for_target(&version, [160, 90], Some(24));
    bind::install(&mut vm, &e);
    let mut size = |name: &str| -> anyhow::Result<usize> {
        let t = e.managed_type(&mut vm, &format!("UnityEngine.LowLevelPhysics.{name}"))?;
        Ok(vm.unmanaged_size(&t)?.unwrap())
    };
    let stride = size("GeometryHolder")?;
    assert_eq!(size("ImmediateTransform")?, TRANSFORM);
    assert_eq!(size("ImmediateContact")?, CONTACT);
    let base = vm.allocate_domain_storage(4096, 16)?;
    let out = base + 3000;
    let counts = base + 4000;
    let coords = |v: &[f32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>();
    // Two unit balls, separated balls, a box facing a sphere, then
    // a sphere on the +X cap of a horizontal capsule.
    for (i, x) in [1.5, 4., 2.0625, 3.25].into_iter().enumerate() {
        for j in 0..2 {
            let tag: i32 = match (i, j) {
                (2, 0) => 3,
                (3, 1) => 2,
                _ => 0,
            };
            let addr = base + j * 1024 + i * stride;
            vm.write_native(addr, &tag.to_le_bytes())?;
            vm.write_native(addr + 4, &coords(&[1., 1.5, 1.]))?;
            vm.write_native(
                base + 2100 + j * 256 + i * TRANSFORM,
                &coords(&[0., 0., 0., 1., if j == 0 { x } else { 0. }, 0., 0.]),
            )?;
        }
    }
    let method = vm.find_method(ph, OWNER, GENERATE, 10)?;
    let ptr = |p: usize| Value::NativeInt(p as isize);
    let mut args = [
        ptr(base),
        ptr(base + 1024),
        ptr(base + 2100),
        ptr(base + 2356),
        Value::I32(4),
        ptr(out),
        Value::I32(4),
        ptr(counts),
        Value::I32(4),
        Value::F32(0.125),
    ];
    vm.fill_guest_memory(out, 0x7b, 4 * CONTACT)?;
    vm.fill_guest_memory(counts, 0x7b, 20)?;
    let count = vm.invoke(method.clone(), &args)?.unwrap().as_i32()?;
    assert_eq!(count, 3);
    let nums = vm.read_native(counts, 20)?;
    assert_eq!(
        [0, 4, 8, 12, 16].map(|i| word(&nums, i)),
        [1, 0, 1, 1, 0x7b7b7b7b]
    );
    let bytes = vm.read_native(out, 4 * CONTACT)?;
    for (idx, (x, n, sep)) in [(0.75, 1., -0.5), (1.0625, 1., 0.0625), (2.25, 1., -0.25)]
        .into_iter()
        .enumerate()
    {
        let i = idx * CONTACT;
        assert!((vec(&bytes, i) - Vec3::X * n).length() < 1e-5);
        assert!((scalar(&bytes, i + 12) - sep).abs() < 1e-5);
        assert!((vec(&bytes, i + 16) - Vec3::X * x).length() < 1e-5);
    }
    assert_eq!(&bytes[3 * CONTACT..], &[0x7b; CONTACT]);
    args[6] = Value::I32(1);
    vm.fill_guest_memory(out, 0x7b, 4 * CONTACT)?;
    assert!(vm.invoke(method.clone(), &args).is_err());
    assert_eq!(vm.read_native(out, 4 * CONTACT)?, vec![0x7b; 4 * CONTACT]);
    args[4] = Value::I32(0);
    assert_eq!(vm.invoke(method, &args)?.unwrap().as_i32()?, 0);
    // Box face patches require all four points and signed penetration.
    let cube = |x| Body {
        shape: Shape::Cuboid {
            half_extents: Vec3::ONE,
        },
        pose: Pose {
            translation: Vec3::X * x,
            ..Default::default()
        },
    };
    let mut points = vec![];
    contacts(&cube(0.), &cube(1.75), 0.01, |p, n, d| {
        points.push((p, n, d))
    })?;
    assert_eq!(points.len(), 4);
    assert!(
        points
            .iter()
            .all(|(p, n, d)| n.x < -0.999 && (d + 0.25).abs() < 1e-5 && (p.x - 0.875).abs() < 1e-5)
    );
    Ok(())
}
