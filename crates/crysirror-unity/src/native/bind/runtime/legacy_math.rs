// SPDX-License-Identifier: MPL-2.0
//! Old standalone Mono returns Quaternion and Matrix4x4 directly. Reuse
//! the injected operations, varying only the argument and return ABI.
use super::{Engine, R, Runtime, Shared, Value, on};
use crysirror_dotnet::clr::metadata::TypeSig;

pub(super) const F32: &str = "System.Single";
pub(super) const VEC3: &str = "UnityEngine.Vector3";

fn legacy_target(
    vm: &Runtime,
    version: &str,
    owner: &str,
    method: &str,
    inputs: &[&str],
) -> Option<String> {
    let family = version.rsplit_once('.')?.0;
    // Verify the actual declaring class, argument passing and return type
    // below. In 3.x and 4.x the public CIL passes structs by reference.
    let major = family.split_once('.')?.0;
    let by_ref = match major {
        "1" | "2" => false,
        "3" | "4" => true,
        "5" if matches!(family, "5.0" | "5.1" | "5.2") => true,
        _ => return None,
    };
    let name = match (major, method) {
        ("1", _) => format!("Internal_{method}Custom"),
        ("2", _) | (_, "Ortho" | "Perspective") => method.to_owned(),
        (_, "SlerpUnclamped") if family != "5.2" => "INTERNAL_CALL_UnclampedSlerp".into(),
        _ => format!("INTERNAL_CALL_{method}"),
    };
    let (id, asm) = vm.assemblies().find(|(_, a)| a.name == "UnityEngine")?;
    let handle = vm.find_method(id, owner, &name, inputs.len()).ok()?;
    let m = asm.method(handle.token).ok()?;
    let sig = &m.signature;
    let value_type = |ty: &TypeSig, expected: &str| matches!(ty, TypeSig::ValueType(t) if asm.type_name(*t).is_ok_and(|n| n == expected));
    if asm.type_name(m.owner).ok()? != owner
        || sig.params.len() != inputs.len()
        || m.body.is_some()
        || m.flags & 0x0410 != 0x10
        || m.impl_flags & 0x1000 == 0
        || m.impl_flags & 3 == 3
        || sig.has_this
        || sig.explicit_this
        || sig.generic_arity != 0
        || sig.sentinel.is_some()
        || !value_type(&sig.return_type, owner)
    {
        return None;
    }
    for (ty, &expected) in sig.params.iter().zip(inputs) {
        let matches = if expected == F32 {
            *ty == TypeSig::R4
        } else if by_ref {
            matches!(ty, TypeSig::ByRef(t) if value_type(t, expected))
        } else {
            value_type(ty, expected)
        };
        if !matches {
            return None;
        }
    }
    Some(name)
}

pub(super) fn direct_result<const N: usize>(
    vm: &mut Runtime,
    e: &Shared,
    owner: &'static str,
    method: &str,
    inputs: &[&str],
    compute: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<[f32; N]> + Clone + Send + Sync + 'static,
) {
    if let Some(name) = legacy_target(vm, &e.unity_version, owner, method, inputs) {
        on(
            vm,
            e,
            owner,
            &[&name],
            inputs.len(),
            true,
            move |e, vm, a| {
                let components = compute(e, vm, a)?;
                e.layouts.make(vm, owner, &components).map(Some)
            },
        );
    }
}

pub(super) fn value_result<const N: usize>(
    vm: &mut Runtime,
    e: &Shared,
    owner: &'static str,
    names: &[&str],
    inputs: &[&str],
    compute: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<[f32; N]> + Clone + Send + Sync + 'static,
) {
    let n = inputs.len();
    if let Some(method) = names
        .first()
        .and_then(|name| name.strip_suffix("_Injected"))
    {
        direct_result(vm, e, owner, method, inputs, compute.clone());
    }
    on(vm, e, owner, names, n + 1, true, move |e, vm, a| {
        let components = compute(e, vm, a)?;
        e.layouts.write(vm, owner, &a[n], &components)?;
        Ok(None)
    });
}

#[test]
#[ignore = "set UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION to an original 1.2–5.6 Mono profile"]
fn original_math_queries() -> anyhow::Result<()> {
    use glam::{Mat4, Quat, Vec3};
    use std::{env, fs, path::PathBuf};
    const Q: &str = "UnityEngine.Quaternion";
    const M: &str = "UnityEngine.Matrix4x4";
    let mut vm = Runtime::with_game_config(Default::default());
    let path = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?).join("UnityEngine.dll");
    let id = vm.load_assembly(&fs::read(&path)?)?;
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    if matches!(version.as_str(), "3.0.0f5" | "3.1.0f4") {
        let corlib = vm.load_assembly(&fs::read(path.with_file_name("mscorlib.dll"))?)?;
        vm.select_core_library_types(corlib, &[])?;
    }
    let e = crate::native::session::empty_engine(&version, [800, 450]);
    crate::native::bind::install(&mut vm, &e);
    let call =
        |vm: &mut Runtime, owner: &str, method: &str, args: &[Value]| -> anyhow::Result<Value> {
            let handle = vm.find_method(id, owner, method, args.len())?;
            if vm.assembly(id)?.method(handle.token)?.body.is_some() {
                assert!(
                    !vm.has_named_binding(owner, method, args.len(), true),
                    "shadowed {owner}.{method}"
                );
            }
            Ok(vm.invoke(handle, args)?.unwrap())
        };
    let axis = |vm: &mut Runtime, v: Vec3| e.layouts.new_vec3(vm, v);
    let (x, y, z) = (
        axis(&mut vm, Vec3::X)?,
        axis(&mut vm, Vec3::Y)?,
        axis(&mut vm, Vec3::Z)?,
    );
    let identity = e.layouts.make(&mut vm, Q, &[0., 0., 0., 1.])?;
    let rotation = if version == "1.2.2" {
        assert!(vm.find_method(id, Q, "AngleAxis", 2).is_err());
        call(
            &mut vm,
            Q,
            "AxisAngle",
            &[y.clone(), Value::F32(std::f32::consts::FRAC_PI_2)],
        )?
    } else {
        call(&mut vm, Q, "AngleAxis", &[Value::F32(90.), y.clone()])?
    };
    let rot = |vm: &mut Runtime, v: &Value| -> anyhow::Result<Quat> { Ok(e.layouts.quat(vm, v)?) };
    assert!((rot(&mut vm, &rotation)? * Vec3::Z).abs_diff_eq(Vec3::X, 1e-5));
    for (name, args) in [
        ("FromToRotation", vec![z.clone(), x.clone()]),
        ("LookRotation", vec![x.clone(), y.clone()]),
        (
            "Lerp",
            vec![identity.clone(), rotation.clone(), Value::F32(2.)],
        ),
        (
            "Slerp",
            vec![identity.clone(), rotation.clone(), Value::F32(2.)],
        ),
    ] {
        let r = call(&mut vm, Q, name, &args)?;
        assert!(
            (rot(&mut vm, &r)? * Vec3::Z).abs_diff_eq(Vec3::X, 1e-5),
            "{name}"
        );
    }
    let inverse = call(&mut vm, Q, "Inverse", std::slice::from_ref(&rotation))?;
    assert!((rot(&mut vm, &inverse)? * Vec3::X).abs_diff_eq(Vec3::Z, 1e-5));
    for name in ["UnclampedSlerp", "SlerpUnclamped", "LerpUnclamped"] {
        if vm.find_method(id, Q, name, 3).is_ok() {
            let r = call(
                &mut vm,
                Q,
                name,
                &[identity.clone(), rotation.clone(), Value::F32(2.)],
            )?;
            let forward = rot(&mut vm, &r)? * Vec3::Z;
            assert!(
                forward.z < -0.75 && (forward.length_squared() - 1.).abs() < 1e-5,
                "{name}"
            );
        }
    }
    let position = axis(&mut vm, Vec3::new(2., 3., 4.))?;
    let scale = axis(&mut vm, Vec3::new(2., 3., 5.))?;
    let m = call(&mut vm, M, "TRS", &[position, rotation, scale])?;
    let matrix = e.layouts.mat4(&mut vm, &m)?;
    assert!(
        matrix
            .transform_point3(Vec3::Z)
            .abs_diff_eq(Vec3::new(7., 3., 4.), 1e-5)
    );
    let inv = call(&mut vm, M, "Inverse", std::slice::from_ref(&m))?;
    assert!((e.layouts.mat4(&mut vm, &inv)? * matrix).abs_diff_eq(Mat4::IDENTITY, 1e-5));
    let tr = call(&mut vm, M, "Transpose", &[m])?;
    let tr = e.layouts.mat4(&mut vm, &tr)?;
    assert_eq!([tr.x_axis.w, tr.y_axis.w, tr.z_axis.w], [2., 3., 4.]);
    // 1.6 has no native Ortho/Perspective.
    if !version.starts_with("1.") {
        let ortho = call(
            &mut vm,
            M,
            "Ortho",
            &[-2., 2., -1., 1., 1., 10.].map(Value::F32),
        )?;
        let proj = call(
            &mut vm,
            M,
            "Perspective",
            &[90., 2., 1., 10.].map(Value::F32),
        )?;
        for mat in [ortho, proj] {
            let m = e.layouts.mat4(&mut vm, &mat)?;
            assert!(
                m.project_point3(Vec3::new(2., 1., -1.))
                    .abs_diff_eq(Vec3::new(1., 1., -1.), 1e-5)
            );
            assert!(
                m.project_point3(Vec3::new(0., 0., -10.))
                    .abs_diff_eq(Vec3::Z, 1e-5)
            );
        }
    }
    Ok(())
}
