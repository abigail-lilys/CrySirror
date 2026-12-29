// SPDX-License-Identifier: MPL-2.0
//! Bridge only the proven static Mono Transform and RectTransform calls to the same world
//! operations used by older Unity CIL. No host address is dereferenced.
use super::*;
use crate::native::bind::props::mono6::{matches_call, pointer_abi_profile, valid_reference};
use crysirror_dotnet::clr::{metadata::TypeSig, runtime::MethodKey};

const TRANSFORM: &str = "UnityEngine.Transform";
const RECT_TRANSFORM: &str = "UnityEngine.RectTransform";

pub(super) fn bind(
    vm: &mut Runtime,
    e: &Shared,
    name: &str,
    types: &[&str],
    callback: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
) {
    bind_receiver(vm, e, TRANSFORM, name, types, callback);
}

pub(super) fn bind_rect(
    vm: &mut Runtime,
    e: &Shared,
    name: &str,
    types: &[&str],
    callback: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
) {
    bind_receiver(vm, e, RECT_TRANSFORM, name, types, callback);
}

fn bind_receiver(
    vm: &mut Runtime,
    e: &Shared,
    owner: &'static str,
    name: &str,
    types: &[&str],
    callback: impl Fn(&Engine, &mut Runtime, &[Value]) -> R<Option<Value>> + Send + Sync + 'static,
) {
    let Some(a) = vm
        .assemblies()
        .find(|(_, a)| {
            a.name == "UnityEngine.CoreModule"
                && pointer_abi_profile(&e.unity_version, a.module_version_id)
        })
        .map(|(a, _)| a)
    else {
        return;
    };
    let Ok(transform) = vm.find_type(a, TRANSFORM) else {
        return;
    };
    let Ok(rect) = vm.find_type(a, RECT_TRANSFORM) else {
        return;
    };
    let mut signatures = vec![TypeSig::I];
    let mut descriptor = vec!["System.IntPtr".to_owned()];
    let mut references = Vec::new();
    for name in types {
        let Ok(ty) = vm.find_type(a, name) else {
            return;
        };
        signatures.push(TypeSig::ByRef(Box::new(TypeSig::ValueType(ty.token))));
        descriptor.push(format!("{name}&"));
        references.push(ty);
    }
    let Ok(method) = vm.find_method(a, owner, name, signatures.len()) else {
        return;
    };
    let Ok(code) = vm.assembly(a).and_then(|a| a.method(method.token)) else {
        return;
    };
    if !matches_call(code, &signatures, &TypeSig::Void)
        || vm.has_any_binding(owner, name, signatures.len(), true)
    {
        return;
    }
    let key = MethodKey {
        type_name: owner.to_owned(),
        name: name.to_owned(),
        parameter_types: descriptor,
        is_static: true,
    };
    let e = e.clone();
    vm.bind(key, move |vm, a| {
        let Some((Value::NativeInt(raw), rest)) = a.split_first() else {
            return Err(host("Transform receiver must be an IntPtr"));
        };
        if *raw == 0 {
            return Err(world::null_reference());
        }
        let id = i32::try_from(*raw).map_err(|_| world::destroyed())?;
        let (value, ty) = {
            let w = e.world()?;
            let object = w.obj(id)?;
            let ty = match (&object.kind, object.class) {
                (Kind::Transform(_), world::CLASS_TRANSFORM) if owner == TRANSFORM => &transform,
                (Kind::Transform(t), world::CLASS_RECT_TRANSFORM) if t.rect.is_some() => &rect,
                _ => return Err(world::destroyed()),
            };
            if &object.ty != ty {
                return Err(world::destroyed());
            }
            let value = Value::Object(object.wrapper.object());
            if w.try_id(&value) != Some(id) {
                return Err(world::destroyed());
            }
            (value, ty)
        };
        if vm.runtime_type(&value)? != *ty
            || vm.get_field(value.as_object()?, "m_CachedPtr")? != a[0]
        {
            return Err(world::destroyed());
        }
        if rest.len() != references.len() {
            return Err(host("Transform call has the wrong argument count"));
        }
        for (arg, expected) in rest.iter().zip(&references) {
            if !valid_reference(vm, arg, Some(expected))? {
                return Err(host("Transform requires the original typed managed ByRef"));
            }
        }
        let mut input = Vec::with_capacity(a.len());
        input.push(value);
        input.extend_from_slice(rest);
        callback(&e, vm, &input)
    });
}

#[cfg(test)]
#[test]
#[ignore = "requires original approved Linux Unity Mono CoreModule"]
fn unity6_transform_typed_traversal_and_pose() -> anyhow::Result<()> {
    use super::*;
    use crate::native::session;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    let a = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine(&version, [1280, 720]);
    crate::native::bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Transform", "Transform.unity", 0);
    e.world()?.active_scene = scene;
    let pg = create_game_object(&e, &mut vm, None, "Parent", false)?;
    let cg = create_game_object(&e, &mut vm, None, "Child", false)?;
    let rg = create_game_object(&e, &mut vm, None, "Rect", true)?;
    let p = e.world()?.transform_of(pg)?;
    let c = e.world()?.transform_of(cg)?;
    let r = e.world()?.transform_of(rg)?;
    e.world()?.set_parent(c, Some(p), false)?;
    let parent = e.world()?.wrapper(p)?;
    let child = e.world()?.wrapper(c)?;
    let rect = e.world()?.wrapper(r)?;
    let typ = "UnityEngine.Transform";
    let call = |vm: &mut Runtime, name: &str, args: &[Value]| -> anyhow::Result<Option<Value>> {
        let m = vm.find_method(a, typ, name, args.len() - 1)?;
        assert!(
            vm.assembly(a)?.method(m.token)?.body.is_some(),
            "{name} must execute original public IL"
        );
        Ok(vm.invoke(m, args)?)
    };
    let set_vec = |vm: &mut Runtime, obj: &Value, name: &str, v: Vec3| -> anyhow::Result<()> {
        let v = e.layouts.new_vec3(vm, v)?;
        assert_eq!(call(vm, name, &[obj.clone(), v])?, None);
        Ok(())
    };
    let get_vec = |vm: &mut Runtime, obj: &Value, name: &str| -> anyhow::Result<Vec3> {
        let v = call(vm, name, std::slice::from_ref(obj))?.unwrap();
        Ok(e.layouts.vec3(vm, &v)?)
    };
    let set_q = |vm: &mut Runtime, obj: &Value, name: &str, q: Quat| -> anyhow::Result<()> {
        let value = e
            .layouts
            .make(vm, "UnityEngine.Quaternion", &q.to_array())?;
        assert_eq!(call(vm, name, &[obj.clone(), value])?, None);
        Ok(())
    };
    let get_q = |vm: &mut Runtime, obj: &Value, name: &str| -> anyhow::Result<Quat> {
        let q = call(vm, name, std::slice::from_ref(obj))?.unwrap();
        Ok(e.layouts.quat(vm, &q)?)
    };
    let near = |x: Vec3, y: Vec3| assert!((x - y).length() < 1e-4, "{x:?} != {y:?}");
    let same_q = |a: Quat, b: Quat| assert!(a.dot(b).abs() > 1. - 1e-5, "{a:?} != {b:?}");
    let pp = Vec3::new(8., 2., -1.);
    let pq = Quat::from_rotation_z(0.6);
    let cp = Vec3::new(1., 2., 3.);
    let cq = Quat::from_rotation_x(0.3);
    let cs = Vec3::new(1., 1.5, 0.5);
    let parent_mat = Mat4::from_scale_rotation_translation(Vec3::splat(2.), pq, pp);
    set_vec(&mut vm, &parent, "set_localPosition", pp)?;
    set_vec(&mut vm, &parent, "set_localScale", Vec3::splat(2.))?;
    set_q(&mut vm, &parent, "set_localRotation", pq)?;
    set_vec(&mut vm, &child, "set_localPosition", cp)?;
    set_vec(&mut vm, &child, "set_localScale", cs)?;
    set_q(&mut vm, &child, "set_localRotation", cq)?;
    near(get_vec(&mut vm, &child, "get_localPosition")?, cp);
    near(
        get_vec(&mut vm, &child, "get_position")?,
        parent_mat.transform_point3(cp),
    );
    near(get_vec(&mut vm, &child, "get_localScale")?, cs);
    near(get_vec(&mut vm, &child, "get_lossyScale")?, 2. * cs);
    same_q(get_q(&mut vm, &child, "get_localRotation")?, cq);
    same_q(get_q(&mut vm, &child, "get_rotation")?, pq * cq);
    let expected = parent_mat * Mat4::from_scale_rotation_translation(cs, cq, cp);
    for (method, wanted) in [
        ("get_localToWorldMatrix", expected),
        ("get_worldToLocalMatrix", expected.inverse()),
    ] {
        let actual = call(&mut vm, method, std::slice::from_ref(&child))?.unwrap();
        let m = e.layouts.mat4(&mut vm, &actual)?;
        for (x, y) in m.to_cols_array().into_iter().zip(wanted.to_cols_array()) {
            assert!((x - y).abs() < 1e-4);
        }
    }
    let v = Vec3::new(2., 5., -3.);
    for (name, back, wanted) in [
        (
            "TransformPoint",
            "InverseTransformPoint",
            expected.transform_point3(v),
        ),
        (
            "TransformVector",
            "InverseTransformVector",
            expected.transform_vector3(v),
        ),
        (
            "TransformDirection",
            "InverseTransformDirection",
            pq * cq * v,
        ),
    ] {
        let x = e.layouts.new_vec3(&mut vm, v)?;
        let y = call(&mut vm, name, &[child.clone(), x])?.unwrap();
        near(e.layouts.vec3(&mut vm, &y)?, wanted);
        let back = call(&mut vm, back, &[child.clone(), y])?.unwrap();
        near(e.layouts.vec3(&mut vm, &back)?, v);
    }
    let new_pos = Vec3::new(-3., 7., 9.);
    let new_rot = Quat::from_rotation_y(1.2);
    set_vec(&mut vm, &child, "set_position", new_pos)?;
    set_q(&mut vm, &child, "set_rotation", new_rot)?;
    near(
        get_vec(&mut vm, &child, "get_localPosition")?,
        parent_mat.inverse().transform_point3(new_pos),
    );
    same_q(
        get_q(&mut vm, &child, "get_localRotation")?,
        pq.inverse() * new_rot,
    );
    let replacement = e.layouts.new_vec3(&mut vm, new_pos + Vec3::X)?;
    let combined_rot = e.layouts.make(
        &mut vm,
        "UnityEngine.Quaternion",
        &Quat::IDENTITY.to_array(),
    )?;
    assert_eq!(
        call(
            &mut vm,
            "SetPositionAndRotation",
            &[child.clone(), replacement, combined_rot]
        )?,
        None
    );
    near(get_vec(&mut vm, &child, "get_position")?, new_pos + Vec3::X);
    same_q(get_q(&mut vm, &child, "get_rotation")?, Quat::IDENTITY);

    // Rewriting the parent's location must invalidate the child's cached
    // matrix. The exact RectTransform subclass legally inherits this surface.
    set_vec(&mut vm, &parent, "set_position", pp + Vec3::Y)?;
    near(
        get_vec(&mut vm, &child, "get_position")?,
        new_pos + Vec3::X + Vec3::Y,
    );
    set_vec(&mut vm, &rect, "set_localPosition", Vec3::new(2., 3., 4.))?;
    near(
        get_vec(&mut vm, &rect, "get_localPosition")?,
        Vec3::new(2., 3., 4.),
    );
    assert_eq!(e.world()?.obj(r)?.class, world::CLASS_RECT_TRANSFORM);

    let native = vm.find_method(a, typ, "set_localPosition_Injected", 2)?;
    let own = Value::NativeInt(c as isize);
    for bad in [
        Value::NativeInt(0),
        Value::NativeInt(cg as isize),
        Value::NativeInt(isize::MAX),
        own.clone(),
    ] {
        assert!(vm.invoke(native.clone(), &[bad, Value::I32(0)]).is_err());
    }
    let obj = child.as_object()?;
    vm.set_field(obj, "m_CachedPtr", Value::NativeInt(p as isize))?;
    let vector = vm.find_type(a, "UnityEngine.Vector3")?;
    let zero = e.layouts.new_vec3(&mut vm, Vec3::ZERO)?;
    let cell = vm.new_array(vector, vec![zero])?;
    let _cell = vm.root(cell)?;
    let cell = Value::ByRef(crysirror_dotnet::clr::value::ManagedByRef::ArrayElement {
        array: cell,
        index: 0,
    });
    let native_get = vm.find_method(a, typ, "get_position_Injected", 2)?;
    assert!(vm.invoke(native_get, &[own.clone(), cell]).is_err());
    vm.set_field(obj, "m_CachedPtr", own)?;
    near(
        get_vec(&mut vm, &child, "get_position")?,
        new_pos + Vec3::X + Vec3::Y,
    );
    // A collapsed parent must not contaminate the sibling axes. Check both
    // sides of the threshold and invalidate the matrix after each scale edit.
    set_vec(&mut vm, &parent, "set_position", pp)?;
    set_q(&mut vm, &parent, "set_localRotation", Quat::IDENTITY)?;
    set_q(&mut vm, &child, "set_localRotation", Quat::IDENTITY)?;
    set_vec(&mut vm, &child, "set_localScale", Vec3::ONE)?;
    for (x, expected_x) in [(0., 0.), (5e-10, 0.), (2., 4.)] {
        set_vec(&mut vm, &parent, "set_localScale", Vec3::new(x, -2., 4.))?;
        let delta = Vec3::new(8., 10., 4.);
        let wanted = Vec3::new(expected_x, -5., 1.);
        set_vec(&mut vm, &child, "set_position", pp + delta)?;
        near(get_vec(&mut vm, &child, "get_localPosition")?, wanted);
        let point = e.layouts.new_vec3(&mut vm, pp + delta)?;
        let point = call(&mut vm, "InverseTransformPoint", &[parent.clone(), point])?.unwrap();
        near(e.layouts.vec3(&mut vm, &point)?, wanted);
        let vector = e.layouts.new_vec3(&mut vm, delta)?;
        let vector = call(&mut vm, "InverseTransformVector", &[child.clone(), vector])?.unwrap();
        near(e.layouts.vec3(&mut vm, &vector)?, wanted);
        let matrix = call(&mut vm, "get_worldToLocalMatrix", std::slice::from_ref(&child))?.unwrap();
        near(e.layouts.mat4(&mut vm, &matrix)?.transform_point3(pp + delta), Vec3::ZERO);
    }

    println!(
        "transform\t{version}\t20 original native paths; nested pose, matrices, subclass, six conversions and cache verified"
    );
    Ok(())
}
