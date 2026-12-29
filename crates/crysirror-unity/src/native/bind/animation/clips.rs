// SPDX-License-Identifier: MPL-2.0
//! AnimationClip time bounds and the original controller's ordered clip table.
mod edit;
mod injected_events;
use super::{on, props};
use crate::managed::{Fields, Value as Field};
use crate::native::{Engine, R, Shared, host, loader};
use crysirror_dotnet::clr::{Runtime, Value, runtime::MethodKey};

pub(super) fn time_bounds(f: &Fields) -> R<(f32, f32)> {
    if !f.bool("m_Legacy").unwrap_or(false)
        && let Some(m) = f.fields("m_MuscleClip")
        && let (Some(start), Some(end)) = (m.float("m_StartTime"), m.float("m_StopTime"))
    {
        return Ok((start as f32, end as f32));
    }
    // Legacy float/vector/quaternion curves carry their times in individual
    // keyframes; object reference keyframes carry time directly on each key.
    if f.array("m_CompressedRotationCurves")
        .is_some_and(|a| !a.is_empty())
    {
        return Err(host("compressed legacy rotation key times are unsupported"));
    }
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for k in [
        "m_RotationCurves",
        "m_EulerCurves",
        "m_PositionCurves",
        "m_ScaleCurves",
        "m_FloatCurves",
        "m_PPtrCurves",
    ] {
        for curve in f.array(k).unwrap_or_default() {
            let Field::Struct(curve) = curve else {
                continue;
            };
            let keys = curve
                .fields("curve")
                .and_then(|v| v.array("m_Curve"))
                .or_else(|| curve.array("curve"));
            for key in keys.unwrap_or_default() {
                if let Field::Struct(key) = key
                    && let Some(time) = key.float("time")
                {
                    lo = lo.min(time as f32);
                    hi = hi.max(time as f32);
                }
            }
        }
    }
    Ok(if lo > hi { (0., 0.) } else { (lo, hi) })
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const CLIP: &str = "UnityEngine.AnimationClip";
    props::table(
        vm,
        e,
        CLIP,
        &[
            ("frameRate", "m_SampleRate", props::P::Float(60.)),
            ("wrapMode", "m_WrapMode", props::P::Int(0)),
        ],
    );
    for name in ["get_length", "get_startTime", "get_stopTime"] {
        on(vm, e, CLIP, &[name], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let (fields, _) = props::component_fields(e, id)?;
            let (start, stop) = time_bounds(&fields)?;
            Ok(Some(Value::F32(match name {
                "get_startTime" => start,
                "get_stopTime" => stop,
                _ => (stop - start).max(0.),
            })))
        });
    }
    for owner in [CLIP, "UnityEngine.Motion"] {
        on(vm, e, owner, &["get_legacy"], 0, false, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::I32(i32::from(
                props::get_num(e, id, "m_Legacy", 0.)? != 0.,
            ))))
        });
    }
    install_clip_data(vm, e);
    on(
        vm,
        e,
        "UnityEngine.RuntimeAnimatorController",
        &["get_animationClips"],
        0,
        false,
        |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            if e.world()?.obj(id)?.class == 221 {
                let key = super::overrides::Asset::id(e, id)?;
                let mut clips = Vec::new();
                for clip in super::overrides::animation_clips(e, key)? {
                    clips.push(clip.wrapper(e, vm)?);
                }
                let ty = e.managed_type(vm, CLIP)?;
                return Ok(Some(Value::Object(vm.new_array(ty, clips)?)));
            }
            let (f, file) = props::component_fields(e, id)?;
            let slots = f
                .array("m_AnimationClips")
                .ok_or_else(|| host("RuntimeAnimatorController has no clip table"))?;
            let file =
                file.ok_or_else(|| host("RuntimeAnimatorController has no serialized file"))?;
            let mut clips = Vec::with_capacity(slots.len());
            for slot in slots {
                let Field::PPtr(p) = slot else {
                    return Err(host("invalid AnimatorController clip reference"));
                };
                clips.push(loader::load_pptr(e, vm, file, *p)?);
            }
            let ty = e.managed_type(vm, CLIP)?;
            Ok(Some(Value::Object(vm.new_array(ty, clips)?)))
        },
    );
}

/// Serialized curve arrays of a clip (legacy and generic).
const CURVES: [&str; 7] = ["m_RotationCurves", "m_CompressedRotationCurves", "m_EulerCurves", "m_PositionCurves", "m_ScaleCurves", "m_FloatCurves", "m_PPtrCurves"];

/// Fields of the managed AnimationEvent and their serialized names.
const EVENT_FIELDS: [(&str, &str); 6] = [
    ("m_Time", "time"),
    ("m_FunctionName", "functionName"),
    ("m_StringParameter", "data"),
    ("m_FloatParameter", "floatParameter"),
    ("m_IntParameter", "intParameter"),
    ("m_MessageOptions", "messageOptions"),
];

fn event_object(e: &crate::native::Engine, vm: &mut Runtime, file: Option<usize>, f: &Fields) -> R<Value> {
    let ty = e.managed_type(vm, "UnityEngine.AnimationEvent")?;
    let obj = vm.new_object(&ty)?;
    for (managed_name, serialized) in EVENT_FIELDS {
        let v = match serialized {
            "time" | "floatParameter" => Value::F32(f.float(serialized).unwrap_or(0.0) as f32),
            "intParameter" | "messageOptions" => Value::I32(f.int(serialized).unwrap_or(0) as i32),
            _ => e.string(vm, f.string(serialized).unwrap_or(""))?.unwrap_or(Value::Null),
        };
        let _ = vm.set_field(obj, managed_name, v);
    }
    let reference = match f.pptr("objectReferenceParameter") {
        Some(p) if p.file_id == props::INSTANCE_FILE => e.world()?.wrapper_opt(Some(p.path_id as i32)),
        Some(p) if p.path_id != 0 => match file { Some(file) => loader::load_pptr(e, vm, file, p)?, None => Value::Null },
        _ => Value::Null,
    };
    let _ = vm.set_field(obj, "m_ObjectReferenceParameter", reference);
    Ok(Value::Object(obj))
}

fn event_fields(e: &crate::native::Engine, vm: &mut Runtime, v: &Value) -> R<Field> {
    let o = v.as_object()?;
    let mut f = Fields::default();
    if super::native_event::active(e) {
        let d = super::native_event::read(vm, v)?;
        let object = if d.object == 0 { crate::PPtr::default() } else { crate::PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(d.object) } };
        for (name, value) in [
            ("time", Field::Float(d.time.into())), ("functionName", Field::String(d.function)),
            ("data", Field::String(d.string)), ("floatParameter", Field::Float(d.float.into())),
            ("intParameter", Field::Int(d.int.into())), ("messageOptions", Field::Int(d.options.into())),
            ("objectReferenceParameter", Field::PPtr(object)),
        ] {
            props::set_field(&mut f, name, value);
        }
        return Ok(Field::Struct(f));
    }
    for (managed_name, serialized) in EVENT_FIELDS {
        let value = vm.get_field(o, managed_name).unwrap_or(Value::Null);
        let field = match serialized {
            "time" | "floatParameter" => Field::Float(f64::from(crate::native::math::f32_arg(&value).unwrap_or(0.0))),
            "intParameter" | "messageOptions" => Field::Int(i64::from(value.as_i32().unwrap_or(0))),
            _ => Field::String(if value.is_null() { String::new() } else { crate::native::text(vm, &value)? }),
        };
        props::set_field(&mut f, serialized, field);
    }
    let reference = vm.get_field(o, "m_ObjectReferenceParameter").unwrap_or(Value::Null);
    let target = e.world()?.try_id(&reference);
    let p = target.map_or(crate::PPtr::default(), |t| crate::PPtr { file_id: props::INSTANCE_FILE, path_id: i64::from(t) });
    props::set_field(&mut f, "objectReferenceParameter", Field::PPtr(p));
    Ok(Field::Struct(f))
}

/// Curve-name hashes of the clip's Animator (class 95) bindings.
fn animator_attributes(f: &Fields) -> Vec<u32> {
    match crate::animator::Clip::decode(f) {
        Ok(c) => c.bindings.iter().filter(|b| b.class_id == 95).map(|b| b.attribute).collect(),
        Err(_) => Vec::new(),
    }
}

fn hashes(names: &[&str]) -> Vec<u32> {
    names.iter().map(|n| crc32fast::hash(n.as_bytes())).collect()
}

/// Root (`RootT`/`RootQ`), motion (`MotionT`/`MotionQ`) and humanoid muscle
/// curves, identified by their curve-name CRC as Mecanim binds them.
fn curve_kinds(f: &Fields) -> (bool, bool, bool) {
    let attrs = animator_attributes(f);
    let root = hashes(&["RootT.x", "RootT.y", "RootT.z", "RootQ.x", "RootQ.y", "RootQ.z", "RootQ.w"]);
    let motion = hashes(&["MotionT.x", "MotionT.y", "MotionT.z", "MotionQ.x", "MotionQ.y", "MotionQ.z", "MotionQ.w"]);
    let muscles: Vec<u32> = (0..crate::humanoid::MUSCLES).filter_map(crate::humanoid::muscle_name).map(|n| crc32fast::hash(n.as_bytes())).collect();
    (
        attrs.iter().any(|a| root.contains(a)),
        attrs.iter().any(|a| motion.contains(a)),
        attrs.iter().any(|a| muscles.contains(a)),
    )
}

fn install_clip_data(vm: &mut Runtime, e: &Shared) {
    use crate::native::math::boolean;
    const AC: &str = "UnityEngine.AnimationClip";
    on(vm, e, AC, &["SampleAnimation"], 2, false, |e, vm, a| {
        let clip = e.world()?.id(&a[0])?;
        let go = e.world()?.id(&a[1])?;
        let time = crate::native::math::f32_arg(&a[2])?;
        let mode = props::get_num(e,clip,"m_WrapMode",0.)? as i32;
        super::legacy::sample_clip(e,vm,go,clip,time,mode)?;
        Ok(None)
    });
    for (name, which) in [("get_hasRootCurves", 0usize), ("get_hasMotionCurves", 1), ("get_humanMotion", 2), ("get_hasRootMotion", 3)] {
        on(vm, e, AC, &[name], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let (f, _) = props::component_fields(e, id)?;
            let (root, motion, human) = curve_kinds(&f);
            Ok(boolean(match which { 0 => root, 1 => motion, 2 => human, _ => root || motion }))
        });
    }
    // Motion: the clip's muscle-clip statistics.
    const MO: &str = "UnityEngine.Motion";
    on(vm, e, MO, &["get_averageSpeed_Injected", "INTERNAL_get_averageSpeed"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let v = props::get_floats(e, id, "m_MuscleClip.m_AverageSpeed", &[0.0; 3])?;
        e.layouts.put_vec3(vm, &a[1], glam::Vec3::new(v[0], v[1], v[2]))?;
        Ok(None)
    });
    on(vm, e, MO, &["get_averageAngularSpeed"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::F32(props::get_num(e, id, "m_MuscleClip.m_AverageAngularSpeed", 0.0)? as f32)))
    });
    on(vm, e, MO, &["get_averageDuration"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, _) = props::component_fields(e, id)?;
        let (start, end) = time_bounds(&f)?;
        Ok(Some(Value::F32((end - start).max(0.0))))
    });
    on(vm, e, MO, &["get_apparentSpeed"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let v = props::get_floats(e, id, "m_MuscleClip.m_AverageSpeed", &[0.0; 3])?;
        Ok(Some(Value::F32(glam::Vec3::new(v[0], v[1], v[2]).length())))
    });
    on(vm, e, MO, &["get_isLooping"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(props::get_num(e, id, "m_MuscleClip.m_LoopTime", 0.0)? != 0.0))
    });
    on(vm, e, MO, &["get_isHumanMotion"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, _) = props::component_fields(e, id)?;
        Ok(boolean(curve_kinds(&f).2))
    });

    const CLIP: &str = "UnityEngine.AnimationClip";
    let get_events = |e: &Engine, vm: &mut Runtime, a: &[Value]| {
        let id = e.world()?.id(&a[0])?;
        let (f, file) = props::component_fields(e, id)?;
        let mut events = Vec::new();
        for ev in f.array("m_Events").unwrap_or_default() {
            if let Field::Struct(ev) = ev {
                events.push(event_object(e, vm, file, ev)?);
            }
        }
        // Events are kept in time order.
        let ty = e.managed_type(vm, "UnityEngine.AnimationEvent")?;
        Ok(Some(Value::Object(vm.new_array(ty, events)?)))
    };
    on(vm, e, CLIP, &["GetEventsInternal"], 0, false, get_events);
    let set_events = |e: &Engine, vm: &mut Runtime, a: &[Value]| {
        let id = e.world()?.id(&a[0])?;
        let items = if a[1].is_null() { Vec::new() } else { vm.array_values(&a[1])? };
        let mut events = Vec::with_capacity(items.len());
        for v in items.iter().filter(|v| !v.is_null()) {
            events.push(event_fields(e, vm, v)?);
        }
        events.sort_by(|x, y| {
            let t = |f: &Field| match f { Field::Struct(f) => f.float("time").unwrap_or(0.0), _ => 0.0 };
            t(x).total_cmp(&t(y))
        });
        props::update_fields(e, id, |f| props::set_field(f, "m_Events", Field::Array(events)))?;
        Ok(None)
    };
    on(vm, e, CLIP, &["SetEventsInternal"], 1, false, set_events);
    injected_events::install(vm, e, get_events, set_events);
    // From 2023 the internal calls exchange event records whose references
    // are handles; the public property still carries the managed array.
    if crate::native::bind::generated_wrappers::applies(&e.unity_version) {
        let engine = e.clone();
        vm.bind(MethodKey::new(CLIP, "get_events", &[], false), move |vm, a| get_events(&engine, vm, a));
        let engine = e.clone();
        vm.bind(MethodKey::new(CLIP, "set_events", &["UnityEngine.AnimationEvent[]"], false), move |vm, a| set_events(&engine, vm, a));
    }
    on(vm, e, CLIP, &["AddEventInternal"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        if a[1].is_null() {
            return Ok(None);
        }
        let event = event_fields(e, vm, &a[1])?;
        props::update_fields(e, id, |f| {
            let mut events = f.array("m_Events").map(<[Field]>::to_vec).unwrap_or_default();
            let time = |f: &Field| match f { Field::Struct(f) => f.float("time").unwrap_or(0.0), _ => 0.0 };
            let at = events.iter().position(|x| time(x) > time(&event)).unwrap_or(events.len());
            events.insert(at, event);
            props::set_field(f, "m_Events", Field::Array(events));
        })?;
        Ok(None)
    });
    props::table(vm, e, CLIP, &[
        ("hasGenericRootTransform", "m_HasGenericRootTransform", props::P::Bool(false)),
        ("hasMotionFloatCurves", "m_HasMotionFloatCurves", props::P::Bool(false)),
    ]);
    let bounds = |e: &crate::native::Engine, vm: &mut Runtime, this: &Value, out: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let c = props::get_floats(e, id, "m_Bounds.m_Center", &[0.0; 3])?;
        let x = props::get_floats(e, id, "m_Bounds.m_Extent", &[0.0; 3])?;
        let v = e.layouts.make(vm, "UnityEngine.Bounds", &[c[0], c[1], c[2], x[0], x[1], x[2]])?;
        crate::native::math::put(vm, out, v)?;
        Ok(None)
    };
    on(vm, e, CLIP, &["get_localBounds_Injected", "INTERNAL_get_localBounds"], 1, false, move |e, vm, a| bounds(e, vm, &a[0], &a[1]));
    let set_bounds = |e: &crate::native::Engine, vm: &mut Runtime, this: &Value, v: &Value| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let b = e.layouts.read(vm, "UnityEngine.Bounds", v)?;
        props::update_fields(e, id, |f| {
            let vec = |x: &[f32]| {
                let mut g = Fields::default();
                for (k, v) in ["x", "y", "z"].iter().zip(x) {
                    props::set_field(&mut g, k, Field::Float(f64::from(*v)));
                }
                Field::Struct(g)
            };
            props::set_field(f, "m_Bounds.m_Center", vec(&b[0..3]));
            props::set_field(f, "m_Bounds.m_Extent", vec(&b[3..6]));
        })?;
        Ok(None)
    };
    on(vm, e, CLIP, &["set_localBounds_Injected", "INTERNAL_set_localBounds"], 1, false, move |e, vm, a| set_bounds(e, vm, &a[0], &a[1]));
    // Empty: no curve of any kind and no events.
    on(vm, e, CLIP, &["get_empty"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let (f, _) = props::component_fields(e, id)?;
        let legacy = CURVES.iter().all(|k| f.array(k).is_none_or(<[Field]>::is_empty));
        let generic = f.fields("m_ClipBindingConstant").and_then(|b| b.array("genericBindings")).is_none_or(<[Field]>::is_empty);
        let events = f.array("m_Events").is_none_or(<[Field]>::is_empty);
        Ok(Some(Value::I32(i32::from(legacy && generic && events))))
    });
    // A script-created clip: a legacy-capable, empty clip at 60 fps.
    on(vm, e, CLIP, &["Internal_CreateAnimationClip"], 1, true, |e, vm, a| {
        let mut f = Fields::default();
        props::set_field(&mut f, "m_SampleRate", Field::Float(60.0));
        props::set_field(&mut f, "m_WrapMode", Field::Int(0));
        props::set_field(&mut f, "m_Legacy", Field::Bool(false));
        for k in CURVES {
            props::set_field(&mut f, k, Field::Array(Vec::new()));
        }
        props::set_field(&mut f, "m_Events", Field::Array(Vec::new()));
        super::super::material::new_asset(e, vm, a[0].as_object()?, 74, "", f)?;
        Ok(None)
    });
    edit::install(vm, e);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_clip_takes_extent_of_every_curve() {
        let curve = |times: [f64; 2]| {
            Field::Struct(Fields(vec![(
                "curve".into(),
                Field::Struct(Fields(vec![(
                    "m_Curve".into(),
                    Field::Array(
                        times
                            .into_iter()
                            .map(|t| Field::Struct(Fields(vec![("time".into(), Field::Float(t))])))
                            .collect(),
                    ),
                )])),
            )]))
        };
        let f = Fields(vec![
            ("m_Legacy".into(), Field::Bool(true)),
            (
                "m_RotationCurves".into(),
                Field::Array(vec![curve([1., 2.])]),
            ),
            ("m_FloatCurves".into(), Field::Array(vec![curve([-1., 3.])])),
        ]);
        assert_eq!(time_bounds(&f).unwrap(), (-1., 3.));
    }
}
