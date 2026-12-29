// SPDX-License-Identifier: MPL-2.0
//! Runtime legacy clips use the same serialized scalar tracks as imported clips.
use super::*;
use crate::native::{
    Engine,
    bind::{
        particles::curve_fields,
        values::{self, Curve, NativeValue},
    },
    text,
};
use std::collections::BTreeMap;

fn binding(e: &Engine, vm: &mut Runtime, handle: &crysirror_dotnet::clr::TypeHandle, property: &str) -> R<(i64, String)> {
    let ty = &*vm.type_name(handle)?;
    let (base, axis) = property.rsplit_once('.').unwrap_or((property, ""));
    let group = match (ty, base, axis) {
        (
            "UnityEngine.Transform" | "UnityEngine.RectTransform",
            "localPosition" | "m_LocalPosition",
            "x" | "y" | "z",
        ) => "m_LocalPosition",
        (
            "UnityEngine.Transform" | "UnityEngine.RectTransform",
            "localScale" | "m_LocalScale",
            "x" | "y" | "z",
        ) => "m_LocalScale",
        (
            "UnityEngine.Transform" | "UnityEngine.RectTransform",
            "localRotation" | "m_LocalRotation",
            "x" | "y" | "z" | "w",
        ) => "m_LocalRotation",
        ("UnityEngine.RectTransform", "anchoredPosition" | "m_AnchoredPosition", "x" | "y") => {
            return Ok((224, format!("m_AnchoredPosition.{axis}")));
        }
        ("UnityEngine.RectTransform", "sizeDelta" | "m_SizeDelta", "x" | "y") => {
            return Ok((224, format!("m_SizeDelta.{axis}")));
        }
        ("UnityEngine.RectTransform", _, "x" | "y" | "z") if base.starts_with("m_") && base != "m_LocalEulerAnglesHint" => return Ok((224, property.to_owned())),
        ("UnityEngine.CanvasGroup", "alpha" | "m_Alpha", "") => return Ok((225, "m_Alpha".into())),
        ("UnityEngine.GameObject", "m_IsActive", "") => return Ok((1, "m_IsActive".into())),
        // Every other property goes by its serialized name.
        _ => {
            if e.derives(vm, handle, "UnityEngine.MonoBehaviour")? {
                return Ok((114, property.to_owned()));
            }
            use crate::native::classes;
            let class = (1..2000).find(|&id| classes::managed(id).as_deref() == Some(ty));
            if let Some(class) = class.filter(|&id| id != 4 && id != 224 && (classes::is_component(id) || id == 21)) {
                return Ok((i64::from(class), property.to_owned()));
            }
            return Err(host(format!(
                "unsupported runtime AnimationClip binding {ty}.{property}"
            )));
        }
    };
    Ok((4, format!("{group}.{axis}")))
}

fn commit(e: &Engine, id: i32, f: Fields) -> R<()> {
    let bounds = time_bounds(&f)?;
    props::update_fields(e, id, |fields| *fields = f)?;
    super::super::legacy::edited(e, id, bounds)
}

fn set_curve(e: &Engine, vm: &mut Runtime, a: &[Value]) -> R<Option<Value>> {
    // 2.0.0 Mac player 1df5b2 checks the session registration before
    // inspecting the binding or dereferencing any curve. Failure is a log.
    if e.unity_version.starts_with("2.0.") && !e.settings()?.curve_key_verified {
        e.warn("AnimationClip.SetCurve: Invalid key");
        return Ok(None);
    }
    let id = e.world()?.id(&a[0])?;
    let (mut f, _) = props::component_fields(e, id)?;
    if f.bool("m_Legacy") != Some(true) && !matches!(e.unity_version.split('.').next(), Some("1" | "2" | "3")) {
        return Err(host("runtime SetCurve requires a legacy AnimationClip"));
    }
    let path = text(vm, &a[1])?;
    let ty = vm
        .type_of_object(&a[2])?
        .ok_or_else(|| host("SetCurve expects System.Type"))?;
    let property = text(vm, &a[3])?;
    let (class, attribute) = binding(e, vm, &ty, &property)?;
    let mut tracks = f.array("m_FloatCurves").unwrap_or_default().to_vec();
    tracks.retain(|track| {
        !matches!(track, Field::Struct(t) if t.string("path")==Some(&path) &&
        t.int("classID")==Some(class) && t.string("attribute")==Some(&attribute))
    });
    if !a[4].is_null() {
        let NativeValue::Curve(curve) = e.native_get(values::ptr(vm, &a[4])?)? else {
            return Err(host("SetCurve expects AnimationCurve"));
        };
        if curve.keys.iter().any(|k| !k.time.is_finite())
            || curve.keys.windows(2).any(|p| p[0].time > p[1].time)
        {
            return Err(host("invalid SetCurve key times"));
        }
        tracks.push(Field::Struct(Fields(vec![
            ("classID".into(), Field::Int(class)),
            ("path".into(), Field::String(path)),
            ("attribute".into(), Field::String(attribute)),
            ("curve".into(), Field::Struct(curve_fields(&curve))),
        ])));
    }
    props::set_field(&mut f, "m_FloatCurves", Field::Array(tracks));
    commit(e, id, f)?;
    Ok(None)
}

// Choose a consistent quaternion hemisphere for successive keys. Flip the
// derivatives with their values, preserving the Hermite tangent direction.
fn align(channels: &mut [Curve; 4]) -> R<()> {
    let mut previous = None;
    let count = channels[0].keys.len();
    if channels.iter().any(|c| c.keys.len() != count) {
        return Err(host("mismatched quaternion key counts"));
    }
    for i in 0..count {
        let time = channels[0].keys[i].time;
        if channels.iter().any(|c| c.keys[i].time != time) {
            return Err(host("unaligned quaternion key times"));
        }
        let mut q =
            glam::Quat::from_array(std::array::from_fn(|axis| channels[axis].keys[i].value));
        if previous.is_some_and(|p| q.dot(p) < 0.) {
            q = -q;
            for channel in channels.iter_mut() {
                let key = &mut channel.keys[i];
                key.value = -key.value;
                key.in_tangent = -key.in_tangent;
                key.out_tangent = -key.out_tangent;
            }
        }
        previous = Some(q);
    }
    Ok(())
}
fn continuity(e: &Engine, id: i32) -> R<Option<Value>> {
    let (mut f, _) = props::component_fields(e, id)?;
    let mut tracks = f.array("m_FloatCurves").unwrap_or_default().to_vec();
    let mut paths = BTreeMap::new();
    for (i, track) in tracks.iter().enumerate() {
        let Field::Struct(t) = track else { continue };
        if t.int("classID") != Some(4) {
            continue;
        }
        let Some(axis) = t
            .string("attribute")
            .and_then(|name| name.strip_prefix("m_LocalRotation."))
        else {
            continue;
        };
        let k = match axis {
            "x" => 0,
            "y" => 1,
            "z" => 2,
            "w" => 3,
            _ => return Err(host("unknown rotation axis")),
        };
        let path = t
            .string("path")
            .ok_or_else(|| host("missing rotation path"))?;
        paths.entry(path.to_owned()).or_insert([None; 4])[k] = Some(i);
    }
    if paths.is_empty() {
        return Ok(None);
    }
    for indices in paths.into_values() {
        let mut channels: [Curve; 4] = std::array::from_fn(|_| Curve::default());
        for (channel, index) in channels.iter_mut().zip(indices) {
            let i = index.ok_or_else(|| host("quaternion continuity requires four channels"))?;
            let Field::Struct(t) = &tracks[i] else {
                unreachable!()
            };
            *channel = values::curve_from_fields(
                t.fields("curve")
                    .ok_or_else(|| host("missing rotation curve"))?,
            );
        }
        align(&mut channels)?;
        for (channel, index) in channels.iter().zip(indices.into_iter().flatten()) {
            let Field::Struct(t) = &mut tracks[index] else {
                unreachable!()
            };
            props::set_field(t, "curve", Field::Struct(curve_fields(channel)));
        }
    }
    props::set_field(&mut f, "m_FloatCurves", Field::Array(tracks));
    commit(e, id, f)?;
    Ok(None)
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    const CLIP: &str = "UnityEngine.AnimationClip";
    // 2.0.0 Mac player 1df504 replaces the process-wide credential.
    // Store only its verification result, scoped to the embedding client.
    if e.unity_version.starts_with("2.0.") {
        on(vm, e, CLIP, &["SetKey"], 1, true, |e, vm, a| {
            let service = {
                let mut settings = e.settings()?;
                settings.curve_key_verified = false;
                settings.publisher.clone()
            };
            let key = text(vm, &a[0])?;
            match service.and_then(|s| s.verify_curve_key(&key)) {
                Some(valid) => e.settings()?.curve_key_verified = valid,
                None => e.warn("AnimationClip.SetKey: no trusted verifier"),
            }
            Ok(None)
        });
    }
    on(vm, e, CLIP, &["GetCurve"], 3, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let path = text(vm, &a[1])?;
        let ty = vm.type_of_object(&a[2])?.ok_or_else(|| host("GetCurve expects System.Type"))?;
        let property = text(vm, &a[3])?;
        let (class, property) = binding(e, vm, &ty, &property)?;
        let (f, _) = props::component_fields(e, id)?;
        for track in f.array("m_FloatCurves").unwrap_or_default() {
            if let Field::Struct(t) = track
                && t.int("classID") == Some(class) && t.string("attribute") == Some(&property)
                && t.string("path") == Some(&path) && let Some(c) = t.fields("curve")
            {
                return values::wrap_curve(e, vm, values::curve_from_fields(c)).map(Some);
            }
        }
        Ok(Some(Value::Null))
    });
    on(vm, e, CLIP, &["SetCurve"], 4, false, set_curve);
    for (prefix, n, static_call) in [("", 0, false), ("INTERNAL_CALL_", 1, true)] {
        on(
            vm,
            e,
            CLIP,
            &[&format!("{prefix}ClearCurves")],
            n,
            static_call,
            |e, _, a| {
                let id = e.world()?.id(&a[0])?;
                let (mut fields, _) = props::component_fields(e, id)?;
                for key in CURVES {
                    props::set_field(&mut fields, key, Field::Array(vec![]));
                }
                commit(e, id, fields)?;
                Ok(None)
            },
        );
        on(
            vm,
            e,
            CLIP,
            &[&format!("{prefix}EnsureQuaternionContinuity")],
            n,
            static_call,
            |e, _, a| {
                let id = e.world()?.id(&a[0])?;
                continuity(e, id)
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::{bind, session};
    use std::{fs, path::PathBuf};

    #[test]
    #[ignore = "Requires the three Unity framework module directories and RuntimeCurves harnesses"]
    fn runtime_curves() -> anyhow::Result<()> {
        let root = PathBuf::from(std::env::var_os("LEGACY_GUI_PROBES").unwrap());
        for version in ["2017.4.24f1", "2018.2.21f1", "2019.4.9f1"] {
            let dir = PathBuf::from(
                std::env::var_os(format!("UNITY_MODULES_{}", &version[..4])).unwrap(),
            );
            let mut vm = Runtime::with_game_config(Default::default());
            for module in ["CoreModule", "AnimationModule"] {
                vm.load_assembly(&fs::read(dir.join(format!("UnityEngine.{module}.dll")))?)?;
            }
            let probe = vm.load_assembly(&fs::read(
                root.join(format!("RuntimeCurves{}.dll", &version[..4])),
            )?)?;
            let e = session::empty_engine(version, [640, 480]);
            bind::install(&mut vm, &e);
            let scene = e.world()?.new_scene("Curves", "Curves.unity", 0);
            e.world()?.active_scene = scene;
            let root = bind::core::create_game_object(&e, &mut vm, None, "Root", false)?;
            let leaf = bind::core::create_game_object(&e, &mut vm, None, "Leaf", false)?;
            let args = {
                let mut w = e.world()?;
                let parent = w.transform_of(root)?;
                let child = w.transform_of(leaf)?;
                w.set_parent(child, Some(parent), false)?;
                [w.wrapper(root)?, w.wrapper(child)?]
            };
            eprintln!("{version} testing AnimationClip.SetCurve and SampleAnimation");
            assert_eq!(
                vm.invoke_static(probe, "RuntimeCurves", "Run", &args)?,
                Some(Value::I32(0)),
                "{version}"
            );
        }
        Ok(())
    }
}
