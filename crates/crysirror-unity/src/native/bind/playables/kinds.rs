// SPDX-License-Identifier: MPL-2.0
//! Native playable types (animation clip/mixer/pose/offset/script, audio
//! clip/mixer, camera, material effect, texture mixer, video clip). Each
//! records its managed struct type, which `GetPlayableType` and
//! `ValidateType` report, and the settings its icalls read and write.
//!
//! Defaults follow the 2019.4 player's constructors: a clip playable applies
//! foot IK and leaves playable IK, start-offset removal and loop-time override
//! off with sample rate -1; a pose playable has all flags off; MotionX-to-delta
//! is absolute; a script playable processes inputs; an audio clip playable
//! has volume 1, pan and spatial blend 0. Layer-mixer layer flags follow the
//! input count; reads past it return false and writes past it are ignored.
//! The settings are stored only: these playables are not evaluated into
//! animation, audio or video output here (see the module notes).
use super::{Playable, handle, put_handle, tables};
use crate::native::bind::on;
use crate::native::math::{bool_arg, boolean, f32_arg};
use crate::native::{Engine, R, Shared, host};
use crysirror_dotnet::clr::heap::RootedObject;
use crysirror_dotnet::clr::{Error, Runtime, Value};
use std::sync::Arc;

#[derive(Clone)]
pub(super) enum Prop {
    Bool(bool),
    F32(f32),
    F64(f64),
    I32(i32),
    Ptr(isize),
    Obj(Option<Arc<RootedObject>>),
    Floats(Vec<f32>),
}

fn argument(message: &str) -> Error {
    Error::Managed { type_name: "System.ArgumentException".into(), message: message.into(), stack_trace: Vec::new() }
}

/// The player's playable validity check.
pub(super) fn invalid(h: isize) -> Error {
    if h == 0 {
        Error::Managed { type_name: "System.ArgumentNullException".into(), message: "The Playable is null.".into(), stack_trace: Vec::new() }
    } else {
        argument("The Playable is invalid. It has either been Disposed or was never created.")
    }
}

fn graph_invalid(h: isize) -> Error {
    if h == 0 {
        Error::Managed { type_name: "System.NullReferenceException".into(), message: "The PlayableGraph is null.".into(), stack_trace: Vec::new() }
    } else {
        argument("The PlayableGraph is invalid. It has either been Disposed or was never created.")
    }
}

fn root(vm: &mut Runtime, v: &Value) -> R<Option<Arc<RootedObject>>> {
    Ok(match v {
        Value::Object(o) => Some(Arc::new(vm.root(*o)?)),
        _ => None,
    })
}

fn with<T>(vm: &Runtime, v: &Value, f: impl FnOnce(&mut Playable) -> T) -> R<T> {
    let h = handle(vm, v)?;
    let mut t = tables()?;
    let p = t.playables.get_mut(&h).ok_or_else(|| invalid(h))?;
    Ok(f(p))
}

fn get(vm: &Runtime, v: &Value, key: &str) -> R<Option<Prop>> {
    with(vm, v, |p| p.props.get(key).cloned())
}

fn set(vm: &Runtime, v: &Value, key: &str, value: Prop) -> R<()> {
    with(vm, v, |p| {
        p.props.insert(key.to_owned(), value);
    })
}

/// Create a playable of managed type `kind` in the graph at `graph`, with
/// its initial settings, and write its handle to `out`.
fn create(vm: &mut Runtime, graph: &Value, out: &Value, kind: &'static str, props: Vec<(&str, Prop)>) -> R<isize> {
    let g = handle(vm, graph)?;
    if !tables()?.graphs.contains_key(&g) {
        return Err(graph_invalid(g));
    }
    let h = super::create_playable(g)?;
    {
        let mut t = tables()?;
        let p = t.playables.get_mut(&h).ok_or_else(|| host("new playable"))?;
        p.kind = Some(kind);
        p.props = props.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    }
    put_handle(vm, out, h)?;
    Ok(h)
}

fn set_inputs(h: isize, n: i32) -> R<()> {
    tables()?.resize_ports(h, n, true)
}

/// The managed type of a typed playable.
pub(super) fn kind_type(e: &Engine, vm: &mut Runtime, kind: &str) -> R<Value> {
    let ty = e.managed_type(vm, kind)?;
    Ok(Value::Object(vm.type_object(&ty)?))
}

fn object(p: Option<Prop>) -> Value {
    match p {
        Some(Prop::Obj(Some(r))) => Value::Object(r.object()),
        _ => Value::Null,
    }
}

fn flag(vm: &mut Runtime, e: &Shared, ty: &'static str, getter: &'static str, setter: &'static str, key: &'static str, default: bool) {
    on(vm, e, ty, &[getter], 1, true, move |_, vm, a| {
        Ok(boolean(match get(vm, &a[0], key)? { Some(Prop::Bool(b)) => b, _ => default }))
    });
    on(vm, e, ty, &[setter], 2, true, move |_, vm, a| {
        let b = bool_arg(&a[1])?;
        set(vm, &a[0], key, Prop::Bool(b))?;
        Ok(None)
    });
}

fn float(vm: &mut Runtime, e: &Shared, ty: &'static str, getter: &'static str, setter: &'static str, key: &'static str, default: f32) {
    on(vm, e, ty, &[getter], 1, true, move |_, vm, a| {
        Ok(Some(Value::F32(match get(vm, &a[0], key)? { Some(Prop::F32(v)) => v, _ => default })))
    });
    on(vm, e, ty, &[setter], 2, true, move |_, vm, a| {
        let v = f32_arg(&a[1])?;
        set(vm, &a[0], key, Prop::F32(v))?;
        Ok(None)
    });
}

fn double(vm: &mut Runtime, e: &Shared, ty: &'static str, getter: &'static str, setter: &'static str, key: &'static str) {
    on(vm, e, ty, &[getter], 1, true, move |_, vm, a| {
        Ok(Some(Value::F64(match get(vm, &a[0], key)? { Some(Prop::F64(v)) => v, _ => 0.0 })))
    });
    on(vm, e, ty, &[setter], 2, true, move |_, vm, a| {
        let v = match a[1] { Value::F64(v) => v, Value::F32(v) => f64::from(v), _ => return Err(host("expected double")) };
        set(vm, &a[0], key, Prop::F64(v))?;
        Ok(None)
    });
}

fn reference(vm: &mut Runtime, e: &Shared, ty: &'static str, getter: &'static str, setter: &'static str, key: &'static str) {
    on(vm, e, ty, &[getter], 1, true, move |_, vm, a| Ok(Some(object(get(vm, &a[0], key)?))));
    on(vm, e, ty, &[setter], 2, true, move |_, vm, a| {
        let r = root(vm, &a[1])?;
        set(vm, &a[0], key, Prop::Obj(r))?;
        Ok(None)
    });
}

fn validate(vm: &mut Runtime, e: &Shared, ty: &'static str) {
    on(vm, e, ty, &["ValidateType"], 1, true, move |_, vm, a| {
        let h = handle(vm, &a[0])?;
        Ok(boolean(tables()?.playables.get(&h).is_some_and(|p| p.kind == Some(ty))))
    });
}

fn legacy_clip(e: &Engine, vm: &mut Runtime, clip: &Value) -> R<bool> {
    if clip.is_null() {
        return Ok(false);
    }
    let id = e.world()?.id(clip)?;
    let _ = vm;
    Ok(crate::native::bind::props::get_num(e, id, "m_Legacy", 0.0)? != 0.0)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    animation(vm, e);
    audio(vm, e);
    experimental(vm, e);
}

fn animation(vm: &mut Runtime, e: &Shared) {
    const CLIP: &str = "UnityEngine.Animations.AnimationClipPlayable";
    on(vm, e, CLIP, &["CreateHandleInternal_Injected"], 3, true, |e, vm, a| {
        if legacy_clip(e, vm, &a[1])? {
            return Err(argument("Legacy clips cannot be used in Playables."));
        }
        let clip = root(vm, &a[1])?;
        create(vm, &a[0], &a[2], CLIP, vec![
            ("clip", Prop::Obj(clip)),
            ("footIK", Prop::Bool(true)),
            ("sampleRate", Prop::F32(-1.0)),
        ])?;
        Ok(boolean(true))
    });
    on(vm, e, CLIP, &["GetAnimationClipInternal"], 1, true, |_, vm, a| Ok(Some(object(get(vm, &a[0], "clip")?))));
    flag(vm, e, CLIP, "GetApplyFootIKInternal", "SetApplyFootIKInternal", "footIK", true);
    flag(vm, e, CLIP, "GetApplyPlayableIKInternal", "SetApplyPlayableIKInternal", "playableIK", false);
    flag(vm, e, CLIP, "GetRemoveStartOffsetInternal", "SetRemoveStartOffsetInternal", "removeStartOffset", false);
    flag(vm, e, CLIP, "GetOverrideLoopTimeInternal", "SetOverrideLoopTimeInternal", "overrideLoopTime", false);
    flag(vm, e, CLIP, "GetLoopTimeInternal", "SetLoopTimeInternal", "loopTime", false);
    float(vm, e, CLIP, "GetSampleRateInternal", "SetSampleRateInternal", "sampleRate", -1.0);

    const MIXER: &str = "UnityEngine.Animations.AnimationMixerPlayable";
    on(vm, e, MIXER, &["CreateHandleInternal_Injected"], 3, true, |_, vm, a| {
        let normalize = bool_arg(&a[1])?;
        create(vm, &a[0], &a[2], MIXER, vec![("normalize", Prop::Bool(normalize))])?;
        Ok(boolean(true))
    });
    on(vm, e, MIXER, &["CreateHandleInternal_Injected"], 4, true, |_, vm, a| {
        let normalize = bool_arg(&a[2])?;
        let h = create(vm, &a[0], &a[3], MIXER, vec![("normalize", Prop::Bool(normalize))])?;
        set_inputs(h, a[1].as_i32()?)?;
        Ok(boolean(true))
    });

    // Weights are not normalized once the option is gone.
    on(vm, e, MIXER, &["CreateHandleInternal_Injected"], 2, true, |_, vm, a| {
        create(vm, &a[0], &a[1], MIXER, vec![("normalize", Prop::Bool(false))])?;
        Ok(boolean(true))
    });

    const LAYER: &str = "UnityEngine.Animations.AnimationLayerMixerPlayable";
    on(vm, e, LAYER, &["CreateHandleInternal_Injected"], 2, true, |_, vm, a| {
        create(vm, &a[0], &a[1], LAYER, Vec::new())?;
        Ok(boolean(true))
    });
    on(vm, e, LAYER, &["IsLayerAdditiveInternal"], 2, true, |_, vm, a| {
        let i = a[1].as_i32()? as u32 as usize;
        Ok(boolean(with(vm, &a[0], |p| i < p.inputs.len() && matches!(p.props.get(&format!("additive:{i}")), Some(Prop::Bool(true))))?))
    });
    on(vm, e, LAYER, &["SetLayerAdditiveInternal"], 3, true, |_, vm, a| {
        let (i, b) = (a[1].as_i32()? as u32 as usize, bool_arg(&a[2])?);
        with(vm, &a[0], |p| if i < p.inputs.len() { p.props.insert(format!("additive:{i}"), Prop::Bool(b)); })?;
        Ok(None)
    });
    on(vm, e, LAYER, &["SetLayerMaskFromAvatarMaskInternal"], 3, true, |_, vm, a| {
        let i = a[1].as_i32()? as u32 as usize;
        let mask = root(vm, &a[2])?;
        with(vm, &a[0], |p| if i < p.inputs.len() { p.props.insert(format!("mask:{i}"), Prop::Obj(mask)); })?;
        Ok(None)
    });

    const MOTION: &str = "UnityEngine.Animations.AnimationMotionXToDeltaPlayable";
    on(vm, e, MOTION, &["CreateHandleInternal_Injected"], 2, true, |_, vm, a| {
        create(vm, &a[0], &a[1], MOTION, vec![("absolute", Prop::Bool(true))])?;
        Ok(boolean(true))
    });
    flag(vm, e, MOTION, "IsAbsoluteMotionInternal", "SetAbsoluteMotionInternal", "absolute", true);

    const OFFSET: &str = "UnityEngine.Animations.AnimationOffsetPlayable";
    on(vm, e, OFFSET, &["CreateHandleInternal_Injected"], 4, true, |e, vm, a| {
        let pos = e.layouts.read(vm, "UnityEngine.Vector3", &a[1])?;
        let rot = e.layouts.read(vm, "UnityEngine.Quaternion", &a[2])?;
        create(vm, &a[0], &a[3], OFFSET, vec![("position", Prop::Floats(pos)), ("rotation", Prop::Floats(rot))])?;
        Ok(boolean(true))
    });
    for (getter, setter, key, ty, default) in [
        ("GetPositionInternal_Injected", "SetPositionInternal_Injected", "position", "UnityEngine.Vector3", vec![0.0f32; 3]),
        ("GetRotationInternal_Injected", "SetRotationInternal_Injected", "rotation", "UnityEngine.Quaternion", vec![0.0, 0.0, 0.0, 1.0]),
    ] {
        let fallback = default.clone();
        on(vm, e, OFFSET, &[getter], 2, true, move |e, vm, a| {
            let v = match get(vm, &a[0], key)? { Some(Prop::Floats(v)) => v, _ => fallback.clone() };
            e.layouts.write(vm, ty, &a[1], &v)?;
            Ok(None)
        });
        on(vm, e, OFFSET, &[setter], 2, true, move |e, vm, a| {
            let v = e.layouts.read(vm, ty, &a[1])?;
            set(vm, &a[0], key, Prop::Floats(v))?;
            Ok(None)
        });
    }

    const POSE: &str = "UnityEngine.Animations.AnimationPosePlayable";
    on(vm, e, POSE, &["CreateHandleInternal_Injected"], 2, true, |_, vm, a| {
        create(vm, &a[0], &a[1], POSE, Vec::new())?;
        Ok(boolean(true))
    });
    flag(vm, e, POSE, "GetMustReadPreviousPoseInternal", "SetMustReadPreviousPoseInternal", "readPrevious", false);
    flag(vm, e, POSE, "GetReadDefaultPoseInternal", "SetReadDefaultPoseInternal", "readDefault", false);
    flag(vm, e, POSE, "GetApplyFootIKInternal", "SetApplyFootIKInternal", "footIK", false);

    const REMOVE_SCALE: &str = "UnityEngine.Animations.AnimationRemoveScalePlayable";
    on(vm, e, REMOVE_SCALE, &["CreateHandleInternal_Injected"], 2, true, |_, vm, a| {
        create(vm, &a[0], &a[1], REMOVE_SCALE, Vec::new())?;
        Ok(boolean(true))
    });

    for script in ["UnityEngine.Animations.AnimationScriptPlayable", "UnityEngine.Experimental.Animations.AnimationScriptPlayable"] {
        on(vm, e, script, &["CreateHandleInternal_Injected"], 3, true, move |e, vm, a| {
            let job = a[2].as_native_int().unwrap_or(0);
            // The playable owns zeroed storage for its job struct.
            let size = match super::super::jobs::reflection_type(e, job) {
                Ok(ty) => vm.unmanaged_size(&ty)?.unwrap_or(0),
                Err(_) => 0,
            };
            let data = vm.allocate_domain_storage(size.max(1), 16)?;
            vm.fill_guest_memory(data, 0, size.max(1))?;
            create(vm, &a[0], &a[1], script, vec![("processInputs", Prop::Bool(true)), ("job", Prop::Ptr(job)), ("jobData", Prop::Ptr(data as isize))])?;
            Ok(boolean(true))
        });
        flag(vm, e, script, "GetProcessInputsInternal_Injected", "SetProcessInputsInternal_Injected", "processInputs", true);
    }

    on(vm, e, "UnityEngine.Animations.AnimationPlayableExtensions", &["SetAnimatedPropertiesInternal"], 2, true, |_, vm, a| {
        let clip = root(vm, &a[1])?;
        set(vm, &a[0], "animatedProperties", Prop::Obj(clip))?;
        Ok(None)
    });
}

fn audio(vm: &mut Runtime, e: &Shared) {
    const CLIP: &str = "UnityEngine.Audio.AudioClipPlayable";
    let domain = super::audio_clip::domain(vm, e);
    on(vm, e, CLIP, &["InternalCreateAudioClipPlayable"], 4, true, move |_, vm, a| {
        let clip = root(vm, &a[1])?;
        let looped = bool_arg(&a[2])?;
        let h = create(vm, &a[0], &a[3], CLIP, vec![("clip", Prop::Obj(clip)), ("looped", Prop::Bool(looped))])?;
        if let Some(p) = tables()?.playables.get_mut(&h) { p.audio = domain.clone(); }
        Ok(boolean(true))
    });
    validate(vm, e, CLIP);
    reference(vm, e, CLIP, "GetClipInternal", "SetClipInternal", "clip");
    flag(vm, e, CLIP, "GetLoopedInternal", "SetLoopedInternal", "looped", false);
    float(vm, e, CLIP, "GetVolumeInternal", "SetVolumeInternal", "volume", 1.0);
    float(vm, e, CLIP, "GetStereoPanInternal", "SetStereoPanInternal", "pan", 0.0);
    float(vm, e, CLIP, "GetSpatialBlendInternal", "SetSpatialBlendInternal", "spatialBlend", 0.0);
    double(vm, e, CLIP, "GetStartDelayInternal", "SetStartDelayInternal", "startDelay");
    double(vm, e, CLIP, "GetPauseDelayInternal", "SetPauseDelayInternal", "pauseDelay");
    super::audio_clip::install(vm, e);

    const MIXER: &str = "UnityEngine.Audio.AudioMixerPlayable";
    on(vm, e, MIXER, &["CreateAudioMixerPlayableInternal"], 3, true, |_, vm, a| {
        let normalize = bool_arg(&a[1])?;
        create(vm, &a[0], &a[2], MIXER, vec![("normalize", Prop::Bool(normalize))])?;
        Ok(boolean(true))
    });
    on(vm, e, MIXER, &["CreateAudioMixerPlayableInternal"], 4, true, |_, vm, a| {
        let normalize = bool_arg(&a[2])?;
        let h = create(vm, &a[0], &a[3], MIXER, vec![("normalize", Prop::Bool(normalize))])?;
        set_inputs(h, a[1].as_i32()?)?;
        Ok(boolean(true))
    });
}

fn experimental(vm: &mut Runtime, e: &Shared) {
    const CAMERA: &str = "UnityEngine.Experimental.Playables.CameraPlayable";
    on(vm, e, CAMERA, &["InternalCreateCameraPlayable"], 3, true, |_, vm, a| {
        let camera = root(vm, &a[1])?;
        create(vm, &a[0], &a[2], CAMERA, vec![("camera", Prop::Obj(camera))])?;
        Ok(boolean(true))
    });
    validate(vm, e, CAMERA);
    reference(vm, e, CAMERA, "GetCameraInternal", "SetCameraInternal", "camera");

    const EFFECT: &str = "UnityEngine.Experimental.Playables.MaterialEffectPlayable";
    on(vm, e, EFFECT, &["InternalCreateMaterialEffectPlayable"], 4, true, |_, vm, a| {
        let material = root(vm, &a[1])?;
        let pass = a[2].as_i32()?;
        create(vm, &a[0], &a[3], EFFECT, vec![("material", Prop::Obj(material)), ("pass", Prop::I32(pass))])?;
        Ok(boolean(true))
    });
    validate(vm, e, EFFECT);
    reference(vm, e, EFFECT, "GetMaterialInternal", "SetMaterialInternal", "material");
    on(vm, e, EFFECT, &["GetPassInternal"], 1, true, |_, vm, a| {
        Ok(Some(Value::I32(match get(vm, &a[0], "pass")? { Some(Prop::I32(v)) => v, _ => 0 })))
    });
    on(vm, e, EFFECT, &["SetPassInternal"], 2, true, |_, vm, a| {
        let pass = a[1].as_i32()?;
        set(vm, &a[0], "pass", Prop::I32(pass))?;
        Ok(None)
    });

    const TEXTURE_MIXER: &str = "UnityEngine.Experimental.Playables.TextureMixerPlayable";
    on(vm, e, TEXTURE_MIXER, &["CreateTextureMixerPlayableInternal"], 2, true, |_, vm, a| {
        create(vm, &a[0], &a[1], TEXTURE_MIXER, Vec::new())?;
        Ok(boolean(true))
    });

    const VIDEO: &str = "UnityEngine.Experimental.Video.VideoClipPlayable";
    on(vm, e, VIDEO, &["InternalCreateVideoClipPlayable"], 4, true, |_, vm, a| {
        let clip = root(vm, &a[1])?;
        let looped = bool_arg(&a[2])?;
        create(vm, &a[0], &a[3], VIDEO, vec![("clip", Prop::Obj(clip)), ("looped", Prop::Bool(looped))])?;
        Ok(boolean(true))
    });
    validate(vm, e, VIDEO);
    reference(vm, e, VIDEO, "GetClipInternal", "SetClipInternal", "clip");
    flag(vm, e, VIDEO, "GetLoopedInternal", "SetLoopedInternal", "looped", false);
    double(vm, e, VIDEO, "GetStartDelayInternal", "SetStartDelayInternal", "startDelay");
    double(vm, e, VIDEO, "GetPauseDelayInternal", "SetPauseDelayInternal", "pauseDelay");
    // Video playables are not decoded, so none is playing.
    on(vm, e, VIDEO, &["GetIsPlayingInternal"], 1, true, |_, vm, a| {
        with(vm, &a[0], |_| ())?;
        Ok(boolean(false))
    });
}
