// SPDX-License-Identifier: MPL-2.0
//! Unity 2019.4.9f1 Windows player ContactFilter2D normal-angle queries.
use super::{Engine, R, Runtime, Shared, Value, bool_arg, boolean, f32_arg, member, on};

// Retail RVA b91900 loads this value for the floor-based reduction and bound
// saturation, but uses exactly 360.0 for the upper end of a wrapped interval.
const PERIOD: f32 = f32::from_bits(0x43b3fffd);
const RAD_TO_DEG: f32 = f32::from_bits(0x42652ee1);
const FILTER: &str = "UnityEngine.ContactFilter2D";

fn filters_angle(outside: bool, raw_lo: f32, raw_hi: f32, angle: f32) -> bool {
    let angle = angle - (angle / PERIOD).floor() * PERIOD;
    // These comparisons preserve the original operand ordering for NaN.
    let mut lo = if -PERIOD > raw_lo {
        -PERIOD
    } else if PERIOD < raw_lo {
        PERIOD
    } else {
        raw_lo
    };
    let mut hi = if 0.0 > raw_hi {
        0.0
    } else if PERIOD < raw_hi {
        PERIOD
    } else {
        raw_hi
    };
    if lo > hi {
        std::mem::swap(&mut lo, &mut hi);
    }
    let rejected = if 0.0 > lo {
        angle > hi && angle != 0.0 && lo + 360.0 > angle
    } else {
        lo > angle || angle > hi
    };
    rejected ^ outside
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2018, 1) {
        return;
    }
    for (name, vector) in [
        ("IsFilteringNormalAngleUsingAngle_Injected", false),
        ("IsFilteringNormalAngle_Injected", true),
    ] {
        on(vm, e, FILTER, &[name], 2, true, move |e: &Engine, vm, a| {
            if !bool_arg(&member(vm, &a[0], "useNormalAngle")?)? {
                return Ok(boolean(false));
            }
            let angle = if vector {
                // Retail entry be2f20 computes atan2(y, x), then calls b91900.
                let n = e.layouts.vec2(vm, &a[1])?;
                (f64::from(n.y).atan2(f64::from(n.x)) as f32) * RAD_TO_DEG
            } else {
                f32_arg(&a[1])?
            };
            let outside = bool_arg(&member(vm, &a[0], "useOutsideNormalAngle")?)?;
            let lo = f32_arg(&member(vm, &a[0], "minNormalAngle")?)?;
            let hi = f32_arg(&member(vm, &a[0], "maxNormalAngle")?)?;
            Ok(boolean(filters_angle(outside, lo, hi, angle)))
        });
    }
}

#[cfg(test)]
#[test]
fn normal_range_matches_retail_wrap_boundaries() {
    for (lo, hi, angle, reject) in [
        (0., 90., 0., false),
        (0., 90., 90., false),
        (0., 90., 91., true),
        (0., 90., 360., false),
        (0., 90., 450., true),
        (0., 90., -360., true),
        (90., 0., 45., false),
        (-90., 90., -90., true),
        (-90., 90., 270., false),
        (-90., 90., 180., true),
        (-90., 90., 359., false),
        (0., 90., f32::NAN, false),
        (10., f32::NAN, -360., false),
    ] {
        assert_eq!(
            filters_angle(false, lo, hi, angle),
            reject,
            "{lo}, {hi}, {angle}"
        );
        assert_eq!(
            filters_angle(true, lo, hi, angle),
            !reject,
            "{lo}, {hi}, {angle}"
        );
    }
}

/// Invoke both retail framework methods through the public managed overloads.
#[cfg(test)]
#[test]
#[ignore = "installed Koikatsu Sunshine 2019.4.9f1 Physics2D and Core modules"]
fn installed_kks_2019_contact_normal_angles() -> anyhow::Result<()> {
    use crysirror_dotnet::clr::value::{ManagedByRef, MethodHandle};
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let physics = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.Physics2DModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);
    let ty = vm.find_type(physics, FILTER)?;
    // Exact MethodDefs 497/498 are same-name, same-arity, different types.
    let id_scalar = MethodHandle::new(physics, 0x060001f2);
    let id_vector = MethodHandle::new(physics, 0x060001f1);
    for (enabled, outside, lo, hi, sample, expected) in [
        (false, true, 0., 90., Value::F32(180.), 0),
        (true, false, 0., 90., Value::F32(90.), 0),
        (true, false, 0., 90., Value::F32(450.), 1),
        (true, true, 0., 90., Value::F32(450.), 0),
        (
            true,
            false,
            -90.,
            90.,
            e.layouts.make(&mut vm, "UnityEngine.Vector2", &[0., -1.])?,
            1,
        ),
        (
            true,
            false,
            0.,
            90.,
            e.layouts.make(&mut vm, "UnityEngine.Vector2", &[0., 1.])?,
            0,
        ),
        (
            true,
            false,
            0.,
            90.,
            e.layouts.make(&mut vm, "UnityEngine.Vector2", &[-1., 0.])?,
            1,
        ),
    ] {
        let Value::Struct(mut data) = vm.default_value(&ty)? else {
            anyhow::bail!("ContactFilter2D layout")
        };
        for (field, value) in &mut data.fields {
            let v = match vm
                .assembly(field.assembly)?
                .field(field.token)?
                .name
                .as_str()
            {
                "useNormalAngle" => Value::I32(i32::from(enabled)),
                "useOutsideNormalAngle" => Value::I32(i32::from(outside)),
                "minNormalAngle" => Value::F32(lo),
                "maxNormalAngle" => Value::F32(hi),
                _ => continue,
            };
            *value = v;
        }
        let object = vm.box_value(Value::Struct(data), &ty)?.as_object()?;
        let _root = vm.root(object)?;
        let method = if matches!(&sample, Value::F32(_)) {
            id_scalar.clone()
        } else {
            id_vector.clone()
        };
        let result = vm
            .invoke(method, &[Value::ByRef(ManagedByRef::Boxed(object)), sample])?
            .unwrap();
        assert_eq!(result.as_i32()?, expected);
    }
    Ok(())
}
