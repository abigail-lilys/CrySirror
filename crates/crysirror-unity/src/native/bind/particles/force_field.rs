// SPDX-License-Identifier: MPL-2.0
//! Force-field parameter curves. The CIL creates non-owning AnimationCurve
//! wrappers around the returned pointers. Keep a stable copy per component,
//! property and end of the range until the component is destroyed.
use super::*;
use crate::native::{
    bind::{
        matches_static_icall,
        props::mono6,
        values::{NativeValue, curve_from_fields},
    },
    math::deref,
};
use crysirror_dotnet::clr::runtime::MethodKey;

const OWNER: &str = "UnityEngine.ParticleSystemForceField";
const CURVE: &str = "UnityEngine.ParticleSystem+MinMaxCurveBlittable";
pub(in crate::native::bind) const CURVES: [(&str, &str); 9] = [
    ("directionX", "m_Parameters.m_DirectionCurveX"),
    ("directionY", "m_Parameters.m_DirectionCurveY"),
    ("directionZ", "m_Parameters.m_DirectionCurveZ"),
    ("gravity", "m_Parameters.m_GravityCurve"),
    ("rotationSpeed", "m_Parameters.m_RotationSpeedCurve"),
    (
        "rotationAttraction",
        "m_Parameters.m_RotationAttractionCurve",
    ),
    ("drag", "m_Parameters.m_DragCurve"),
    ("vectorFieldSpeed", "m_Parameters.m_VectorFieldSpeedCurve"),
    (
        "vectorFieldAttraction",
        "m_Parameters.m_VectorFieldAttractionCurve",
    ),
];

fn pair(vm: &mut Runtime, prop: &str) -> Option<(TypeHandle, TypeHandle, [MethodKey; 2])> {
    let module = vm
        .assemblies()
        .find(|(_, a)| a.name == "UnityEngine.ParticleSystemModule")?
        .0;
    let owner = vm.find_type(module, OWNER).ok()?;
    let curve = vm.find_type(module, CURVE).ok()?;
    let names = [
        format!("get_{prop}Blittable_Injected"),
        format!("set_{prop}Blittable_Injected"),
    ];
    let mut keys = Vec::with_capacity(2);
    for name in &names {
        let m = vm.find_method(module, OWNER, name, 2).ok()?;
        let md = vm.assembly(module).ok()?.method(m.token).ok()?;
        let TypeSig::ByRef(inner) = md.signature.params.get(1)? else {
            return None;
        };
        let TypeSig::ValueType(token) = **inner else {
            return None;
        };
        let params = [TypeSig::I, TypeSig::ByRef(inner.clone())];
        if md.owner != owner.token
            || !matches_static_icall(md, &params, &TypeSig::Void)
            || vm.resolve_type(module, token, &[], &[]).ok()? != curve
        {
            return None;
        }
        let parameter_types = params
            .iter()
            .map(|p| {
                vm.signature_type(module, p, &[], &[])
                    .and_then(|t| vm.type_name(&t))
            })
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        keys.push(MethodKey {
            type_name: OWNER.into(),
            name: name.clone(),
            parameter_types,
            is_static: true,
        });
    }
    Some((owner, curve, keys.try_into().ok()?))
}

pub(in crate::native::bind) fn install_pair(
    vm: &mut Runtime,
    e: &Shared,
    prop: &str,
    path: &'static str,
) -> bool {
    let Some((owner, ty, names)) = pair(vm, prop) else {
        return false;
    };
    for (i, key) in names.into_iter().enumerate() {
        let engine = e.clone();
        let (owner, ty) = (owner.clone(), ty.clone());
        vm.bind(key, move |vm, a| {
            let e = &engine;
            let obj = mono6::component_receiver(e, vm, &owner, 330, &a[0])?;
            let id = e.world()?.id(&obj)?;
            if !mono6::valid_reference(vm, &a[1], Some(&ty))? {
                return Err(host("expected MinMaxCurveBlittable by reference"));
            }
            if i == 0 {
                let data = read(e, vm, id, path, &ty)?;
                put(vm, &a[1], data)?;
            } else {
                let input = deref(vm, &a[1])?;
                for field in ["m_CurveMax", "m_CurveMin"] {
                    if let Value::NativeInt(p) = super::super::extras::get_field(vm, &input, field)?
                        && p != 0
                        && !matches!(e.native_get(p)?, NativeValue::Curve(_))
                    {
                        return Err(host("force field requires an AnimationCurve"));
                    }
                }
                let Some(managed::Value::Struct(data)) = to_serialized(e, vm, &input, path)? else {
                    return Err(host("expected MinMaxCurveBlittable"));
                };
                for field in ["maxCurve", "minCurve"] {
                    if let Some(keys) = data.fields(field)
                        && let Some(&ptr) = e
                            .particles()?
                            .force_curves
                            .get(&id)
                            .and_then(|pairs| pairs.get(&(path, field)))
                    {
                        e.native_set(ptr, NativeValue::Curve(curve_from_fields(keys)))?;
                    }
                }
                props::update_fields(e, id, |f| {
                    props::set_field(f, path, managed::Value::Struct(data))
                })?;
            }
            Ok(None)
        });
    }
    true
}

fn read(e: &Engine, vm: &mut Runtime, id: i32, path: &'static str, ty: &TypeHandle) -> R<Value> {
    let data = props::with_fields(e, id, |fields, _| match props::field(fields, path) {
        Some(managed::Value::Struct(f)) => f.clone(),
        _ => Fields(vec![]),
    })?;
    let scalars = Fields(
        data.0
            .iter()
            .filter(|(k, _)| matches!(k.as_str(), "minMaxState" | "scalar" | "minScalar"))
            .cloned()
            .collect(),
    );
    let Value::Struct(mut value) = min_max_curve(e, vm, ty, &scalars)? else {
        return Err(host("expected MinMaxCurveBlittable layout"));
    };
    for (src, dst) in [("maxCurve", "m_CurveMax"), ("minCurve", "m_CurveMin")] {
        if let Some(keys) = data.fields(src) {
            let mut state = e.particles()?;
            let pair = state.force_curves.entry(id).or_default();
            let ptr = match pair.entry((path, src)) {
                std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    *entry.insert(e.native_new(NativeValue::Curve(curve_from_fields(keys)))?)
                }
            };
            set_struct_field(vm, &mut value, ty, dst, Value::NativeInt(ptr))?;
        }
    }
    Ok(Value::Struct(value))
}

#[cfg(test)]
#[test]
#[ignore = "requires Unity 6 original Linux Mono modules"]
fn original_force_field_curves() -> anyhow::Result<()> {
    use crate::native::{
        bind::{
            self,
            core::{add_component, create_game_object},
            extras::get_field,
            values::{self, Curve, Key},
        },
        session,
    };
    use anyhow::Context;
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "SharedInternals",
        "ManagedKernel",
        "Scripting",
        "Core",
        "ParticleSystem",
    ] {
        let f = dir.join(format!("UnityEngine.{name}Module.dll"));
        if f.is_file() {
            vm.load_assembly(&std::fs::read(f)?)?;
        }
    }
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [640, 360],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let (owner, _, _) = pair(&mut vm, "drag").context("force-field curve ABI")?;
    let asm = owner.assembly;
    let scene = e.world()?.new_scene("Forces", "Forces.unity", 0);
    e.world()?.scene_mut(scene).unwrap().loaded = true;
    e.world()?.active_scene = scene;
    let go = create_game_object(&e, &mut vm, None, "Force", false)?;
    let id = add_component(&e, &mut vm, go, &owner)?;
    let obj = e.world()?.wrapper(id)?;
    let curve = vm.find_type(asm, "UnityEngine.ParticleSystem+MinMaxCurve")?;
    let mut getters = Vec::new();
    for (index, (prop, _)) in CURVES.iter().enumerate() {
        let setter = vm.find_method(asm, OWNER, &format!("set_{prop}"), 1)?;
        let getter = vm.find_method(asm, OWNER, &format!("get_{prop}"), 0)?;
        let Value::Struct(mut v) = vm.default_value(&curve)? else {
            unreachable!()
        };
        set_struct_field(&mut vm, &mut v, &curve, "m_Mode", Value::I32(3))?;
        set_struct_field(
            &mut vm,
            &mut v,
            &curve,
            "m_ConstantMin",
            Value::F32(-1. - index as f32),
        )?;
        set_struct_field(
            &mut vm,
            &mut v,
            &curve,
            "m_ConstantMax",
            Value::F32(10. + index as f32),
        )?;
        vm.invoke(setter, &[obj.clone(), Value::Struct(v)])
            .with_context(|| format!("set {prop}"))?;
        getters.push(getter);
    }
    for (i, get) in getters.into_iter().enumerate() {
        let output = vm.invoke(get, &[obj.clone()])?.context("range")?;
        assert_eq!(get_field(&vm, &output, "m_Mode")?.as_i32()?, 3);
        assert_eq!(
            get_field(&vm, &output, "m_ConstantMin")?.as_f32()?,
            -1. - i as f32
        );
        assert_eq!(
            get_field(&vm, &output, "m_ConstantMax")?.as_f32()?,
            10. + i as f32
        );
    }
    let setter = vm.find_method(asm, OWNER, "set_drag", 1)?;
    let getter = vm.find_method(asm, OWNER, "get_drag", 0)?;
    let key = Key {
        time: 0.,
        value: 6.,
        in_tangent: 0.,
        out_tangent: 0.,
        mode: 0,
        in_weight: 0.,
        out_weight: 0.,
    };
    let source = values::wrap_curve(
        &e,
        &mut vm,
        Curve {
            keys: vec![key],
            ..Default::default()
        },
    )?;
    let src = values::ptr(&mut vm, &source)?;
    let Value::Struct(mut v) = vm.default_value(&curve)? else {
        unreachable!()
    };
    set_struct_field(&mut vm, &mut v, &curve, "m_Mode", Value::I32(1))?;
    set_struct_field(
        &mut vm,
        &mut v,
        &curve,
        "m_CurveMultiplier",
        Value::F32(2.5),
    )?;
    set_struct_field(&mut vm, &mut v, &curve, "m_CurveMax", source)?;
    vm.invoke(setter, &[obj.clone(), Value::Struct(v)])?;
    e.native_drop(src);
    let mut borrowed = None;
    for _ in 0..2 {
        let out = vm
            .invoke(getter.clone(), &[obj.clone()])?
            .context("curve")?;
        assert_eq!(get_field(&vm, &out, "m_CurveMultiplier")?.as_f32()?, 2.5);
        let c = get_field(&vm, &out, "m_CurveMax")?;
        let handle = values::ptr(&mut vm, &c)?;
        assert_ne!(handle, src);
        assert_eq!(*borrowed.get_or_insert(handle), handle);
        let NativeValue::Curve(copy) = e.native_get(handle)? else {
            unreachable!()
        };
        assert_eq!(copy.evaluate(0.5), 6.);
    }
    super::forget(&e, id)?;
    assert!(e.native_get(borrowed.unwrap()).is_err());
    Ok(())
}
