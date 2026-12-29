// SPDX-License-Identifier: MPL-2.0
//! Unity 2019.4.9f1 AudioLowPassFilter wrapped curve API.
use super::{Engine, R, Runtime, Shared, Value, host, managed, on, props};
use crate::native::bind::{
    lines, particles,
    values::{Curve, NativeValue, curve_from_fields},
};

const OWNER: &str = "UnityEngine.AudioLowPassFilter";
const FIELD: &str = "lowpassLevelCustomCurve";
const EMPTY: &str = "AudioLowPassFilter.customCutoffCurve must be passed an AnimationCurve with at least 1 element.";

fn normalized(mut curve: Curve) -> Curve {
    // KKS a6fe40 compares the last key time to 1.0, then 7584b0
    // scales key time and the inverse of both slopes, not values/weights.
    if let Some(last) = curve.keys.last().filter(|last| last.time > 1.0) {
        let scale = 1.0 / last.time;
        for key in &mut curve.keys {
            key.time *= scale;
            key.in_tangent /= scale;
            key.out_tangent /= scale;
        }
    }
    curve
}

fn set(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    let id = e.world()?.id(&a[0])?;
    if a[1].is_null() {
        return Err(crysirror_dotnet::clr::Error::Managed {
            type_name: "System.ArgumentNullException".into(),
            message: "value".into(),
            stack_trace: Vec::new(),
        });
    }
    let Value::NativeInt(pointer) = vm.get_field(a[1].as_object()?, "m_Ptr")? else {
        return Err(host("AnimationCurve without native pointer"));
    };
    let NativeValue::Curve(input) = e.native_get(pointer)? else {
        return Err(host("expected AnimationCurve native value"));
    };
    if input.keys.is_empty() {
        // KKS a8fa78 branches to the Unity logging path and leaves data alone.
        let mut log = crate::native::lock(&e.log, "AudioLowPassFilter")?;
        if log.len() < 10_000 {
            log.push(EMPTY.to_owned());
        }
        return Ok(None);
    }
    let (fields, _) = props::component_fields(e, id)?;
    if let Some(managed::Value::Struct(old)) = props::field(&fields, FIELD)
        && curve_from_fields(old) == input
    {
        return Ok(None);
    }
    let field = managed::Value::Struct(particles::curve_fields(&normalized(input)));
    props::update_fields(e, id, |f| props::set_field(f, FIELD, field))?;
    Ok(None)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.since(2018, 1) {
        on(
            vm,
            e,
            OWNER,
            &["GetCustomLowpassLevelCurveCopy"],
            0,
            false,
            |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                Ok(Some(lines::curve_object(e, vm, id, FIELD)?))
            },
        );
        on(
            vm,
            e,
            OWNER,
            &["SetCustomLowpassLevelCurveHelper"],
            2,
            true,
            set,
        );
    }
}

#[cfg(test)]
#[test]
#[ignore = "installed Koikatsu Sunshine 2019.4.9f1 Core and Audio modules"]
fn installed_kks_2019_lowpass_curve_copies_and_rescales() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&std::fs::read(dir.join("mscorlib.dll"))?)?;
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let audio = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.AudioModule.dll"))?)?;
    let e = crate::native::session::empty_engine("2019.4.9f1", [640, 480]);
    crate::native::bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Sound", "Sound.unity", 0);
    e.world()?.active_scene = scene;
    let owner =
        crate::native::bind::core::create_game_object(&e, &mut vm, None, "AudioProbe", false)?;
    let ty = e.managed_type(&vm, OWNER)?;
    let id = crate::native::bind::core::add_component(&e, &mut vm, owner, &ty)?;
    let filter = e.world()?.wrapper(id)?;
    let source = vm
        .invoke_static(
            core,
            "UnityEngine.AnimationCurve",
            "Linear",
            &[0., 0.25, 2., 0.75].map(Value::F32),
        )?
        .unwrap();
    let set = vm.find_method(audio, OWNER, "set_customCutoffCurve", 1)?;
    let get = vm.find_method(audio, OWNER, "get_customCutoffCurve", 0)?;
    let evaluate = vm.find_method(core, "UnityEngine.AnimationCurve", "Evaluate", 1)?;
    vm.invoke(set.clone(), &[filter.clone(), source.clone()])?;
    let copy = vm.invoke(get.clone(), &[filter.clone()])?.unwrap();
    let copy2 = vm.invoke(get.clone(), &[filter.clone()])?.unwrap();
    assert_ne!(copy, source);
    assert_ne!(copy, copy2);
    let at = |vm: &mut Runtime, c: Value, time: f32| -> anyhow::Result<f32> {
        Ok(vm
            .invoke(evaluate.clone(), &[c, Value::F32(time)])?
            .unwrap()
            .as_f32()?)
    };
    assert!((at(&mut vm, source, 0.5)? - 0.375).abs() < 1e-5);
    assert!((at(&mut vm, copy, 0.5)? - 0.5).abs() < 1e-5);
    assert!((at(&mut vm, copy2, 1.0)? - 0.75).abs() < 1e-5);
    // A freshly allocated managed curve with zero keys, using its real constructor.
    let ty = e.managed_type(&vm, "UnityEngine.AnimationCurve")?;
    let empty = Value::Object(vm.new_object(&ty)?);
    let ctor = vm.find_method(core, "UnityEngine.AnimationCurve", ".ctor", 0)?;
    vm.invoke(ctor, &[empty.clone()])?;
    vm.invoke(set.clone(), &[filter.clone(), empty])?;
    assert_eq!(
        e.log
            .lock()
            .unwrap()
            .iter()
            .filter(|m| m.as_str() == EMPTY)
            .count(),
        1
    );
    let after_empty = vm.invoke(get, &[filter.clone()])?.unwrap();
    assert!((at(&mut vm, after_empty, 0.5)? - 0.5).abs() < 1e-5);
    let err = vm.invoke(set, &[filter, Value::Null]).unwrap_err();
    assert!(err.to_string().contains("ArgumentNullException"));
    Ok(())
}
