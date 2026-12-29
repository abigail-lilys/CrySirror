// SPDX-License-Identifier: MPL-2.0
//! Unity 5.6 Director. Graph, node and output are (IntPtr, int) value
//! types. The older Director.Playable object has a different lifetime.
use super::*;
const G: &str = "UnityEngine.Experimental.Director.PlayableGraph";
const H: &str = "UnityEngine.Experimental.Director.PlayableHandle";
const X: &str = "UnityEngine.Experimental.Director.AnimationPlayableGraphExtensions";
const C: &str = "UnityEngine.Experimental.Director.AnimationClipPlayable";

pub(super) fn forward(
    vm: &mut Runtime,
    e: &Shared,
    old: &str,
    name: &str,
    n: usize,
    owner: &str,
    target: &str,
) {
    if let Some(cb) = vm.named_callback(owner, target, n, true) {
        on(vm, e, old, &[name], n, true, move |_, vm, a| cb(vm, a));
    }
}
pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.unity_version.starts_with("5.6.") {
        return;
    }
    for (old, new, n) in [
        ("InternalCreate", "Create", 1),
        ("DestroyInternal", "Destroy", 1),
        ("IsValidInternal", "IsValid", 1),
        ("InternalIsDone", "IsDone", 1),
        ("InternalPlay", "Play", 1),
        ("InternalStop", "Stop", 1),
        ("InternalEvaluate", "Evaluate", 2),
        (
            "InternalCreateScriptOutput",
            "CreateScriptOutputInternal",
            3,
        ),
        ("InternalDestroyOutput", "DestroyOutputInternal", 2),
        ("InternalPlayableCount", "GetPlayableCount", 1),
        ("InternalRootPlayableCount", "GetRootPlayableCount", 1),
        ("INTERNAL_CALL_ConnectInternal", "ConnectInternal", 5),
        ("INTERNAL_CALL_DisconnectInternal", "DisconnectInternal", 3),
        (
            "INTERNAL_CALL_InternalDestroyPlayable",
            "DestroyPlayableInternal",
            2,
        ),
        (
            "INTERNAL_CALL_InternalDestroySubgraph",
            "DestroySubgraphInternal",
            2,
        ),
    ] {
        forward(vm, e, G, old, n, GRAPH, &format!("{new}_Injected"))
    }
    if let Some(cb) = vm.named_callback(GRAPH, "GetRootPlayableInternal_Injected", 3, true) {
        on(
            vm,
            e,
            G,
            &["INTERNAL_CALL_InternalGetRootPlayable"],
            3,
            true,
            move |_, vm, a| cb(vm, &[a[1].clone(), a[0].clone(), a[2].clone()]),
        );
    }
    on(
        vm,
        e,
        G,
        &["INTERNAL_CALL_InternalCreatePlayable"],
        2,
        true,
        |_, vm, a| {
            let h = create_playable(handle(vm, &a[0])?)?;
            put_handle(vm, &a[1], h)?;
            Ok(boolean(true))
        },
    );
    on(
        vm,
        e,
        G,
        &["INTERNAL_CALL_InternalCreateScriptPlayable"],
        3,
        true,
        |_, vm, a| {
            let graph = handle(vm, &a[0])?;
            let ty = vm
                .type_of_object(&a[2])?
                .ok_or_else(|| host("expected playable type"))?;
            let obj = vm.new_object(&ty)?;
            let root = Arc::new(vm.root(obj)?);
            let ctor = vm.find_method(ty.assembly, &vm.type_name(&ty)?, ".ctor", 0)?;
            vm.invoke(ctor, &[Value::Object(obj)])?;
            let h = create_playable(graph)?;
            tables()?
                .playables
                .get_mut(&h)
                .ok_or_else(|| kinds::invalid(h))?
                .script = Some(root);
            put_handle(vm, &a[1], h)?;
            Ok(Some(Value::Object(obj)))
        },
    );
    for (name, n) in [
        ("CanChangeInputs", 1),
        ("CanDestroy", 1),
        ("CanSetWeights", 1),
        ("GetDuration", 1),
        ("GetGraph", 2),
        ("GetInputCount", 1),
        ("GetInputWeightFromIndex", 2),
        ("GetOutputCount", 1),
        ("GetPlayState", 1),
        ("GetSpeed", 1),
        ("GetTime", 1),
        ("IsValid", 1),
        ("SetDuration", 2),
        ("SetInputCount", 2),
        ("SetInputWeightFromIndex", 3),
        ("SetOutputCount", 2),
        ("SetSpeed", 2),
        ("SetTime", 2),
    ] {
        forward(
            vm,
            e,
            H,
            &format!("INTERNAL_CALL_{name}Internal"),
            n,
            HANDLE,
            &format!("{name}_Injected"),
        )
    }
    for (old, new, n) in [
        ("GetInputInternal", "GetInputHandle", 3),
        ("GetOutputInternal", "GetOutputHandle", 3),
        ("InternalGetDone", "IsDone", 1),
        ("InternalSetDone", "SetDone", 2),
        ("GetScriptInstance", "GetScriptInstance", 1),
        ("SetScriptInstance", "SetScriptInstance", 2),
    ] {
        forward(
            vm,
            e,
            H,
            &format!("INTERNAL_CALL_{old}"),
            n,
            HANDLE,
            &format!("{new}_Injected"),
        )
    }
    on(
        vm,
        e,
        H,
        &["INTERNAL_CALL_SetPlayStateInternal"],
        2,
        true,
        |_, vm, a| {
            let playing = match a[1].as_i32()? {
                0 => false,
                1 => true,
                _ => return Err(host("unsupported Director.PlayState")),
            };
            playable(vm, &a[0], |p| p.playing = playing)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        H,
        &["INTERNAL_CALL_GetPlayableTypeOf"],
        1,
        true,
        |e, vm, a| {
            let (script, kind) = playable(vm, &a[0], |p| (p.script.clone(), p.kind))?;
            let ty = if let Some(obj) = script {
                vm.runtime_type(&Value::Object(obj.object()))?
            } else {
                let short = kind
                    .and_then(|k| k.rsplit('.').next())
                    .unwrap_or("Playable");
                e.managed_type(vm, &format!("UnityEngine.Experimental.Director.{short}"))?
            };
            Ok(Some(Value::Object(vm.type_object(&ty)?)))
        },
    );
    for (owner, kind, label) in [
        (G, outputs::OutputKind::Script, "Script"),
        (
            "UnityEngine.Experimental.Director.AudioPlayableGraphExtensions",
            outputs::OutputKind::Audio,
            "Audio",
        ),
    ] {
        on(
            vm,
            e,
            owner,
            &[&format!("internal{label}OutputCount")],
            1,
            true,
            move |_, vm, a| {
                let all = outputs::of_kind(handle(vm, &a[0])?, Some(kind))?;
                Ok(Some(Value::I32(all.len() as i32)))
            },
        );
        on(
            vm,
            e,
            owner,
            &[&format!("InternalGet{label}Output")],
            3,
            true,
            move |_, vm, a| {
                let all = outputs::of_kind(handle(vm, &a[0])?, Some(kind))?;
                let out = all.get(a[1].as_i32()? as usize).copied();
                put_handle(vm, &a[2], out.unwrap_or(0))?;
                Ok(boolean(out.is_some()))
            },
        );
    }
    for (name, n) in [
        ("GetInternalReferenceObject", 1),
        ("SetInternalReferenceObject", 2),
        ("GetInternalUserData", 1),
        ("SetInternalUserData", 2),
        ("INTERNAL_CALL_InternalGetSourcePlayable", 2),
        ("INTERNAL_CALL_InternalSetSourcePlayable", 2),
        ("InternalGetSourceInputPort", 1),
        ("InternalSetSourceInputPort", 2),
        ("InternalGetWeight", 1),
        ("InternalSetWeight", 2),
        ("IsValidInternal", 1),
    ] {
        let stem = name
            .trim_start_matches("INTERNAL_CALL_")
            .replace("Internal", "");
        forward(
            vm,
            e,
            "UnityEngine.Experimental.Director.PlayableOutput",
            name,
            n,
            "UnityEngine.Playables.PlayableOutputHandle",
            &format!("{stem}_Injected"),
        );
    }
    for (name, n) in [
        ("InternalAnimationOutputCount", 1),
        ("InternalCreateAnimationOutput", 3),
        ("InternalDestroyOutput", 2),
        ("InternalGetAnimationOutput", 3),
        ("InternalSyncUpdateAndTimeMode", 2),
    ] {
        forward(
            vm,
            e,
            X,
            name,
            n,
            "UnityEngine.Animations.AnimationPlayableGraphExtensions",
            name,
        );
    }
    for (name, n) in [("InternalGetTarget", 1), ("InternalSetTarget", 2)] {
        forward(
            vm,
            e,
            "UnityEngine.Experimental.Director.AnimationPlayableOutput",
            name,
            n,
            "UnityEngine.Animations.AnimationPlayableOutput",
            name,
        );
    }
    for (kind, n) in [
        ("AnimationClipPlayable", 3),
        ("AnimationMixerPlayable", 4),
        ("AnimationLayerMixerPlayable", 2),
        ("AnimationOffsetPlayable", 4),
        ("AnimationMotionXToDeltaPlayable", 2),
        ("AnimatorControllerPlayable", 3),
    ] {
        forward(
            vm,
            e,
            X,
            &format!("INTERNAL_CALL_InternalCreate{kind}"),
            n,
            &format!("UnityEngine.Animations.{kind}"),
            "CreateHandleInternal_Injected",
        );
    }
    for name in ["GetPosition", "SetPosition", "GetRotation", "SetRotation"] {
        forward(
            vm,
            e,
            "UnityEngine.Experimental.Director.AnimationOffsetPlayable",
            &format!("INTERNAL_CALL_{name}"),
            2,
            "UnityEngine.Animations.AnimationOffsetPlayable",
            &format!("{name}Internal_Injected"),
        );
    }
    for (name, n) in [
        ("GetAnimationClip", 1),
        ("GetApplyFootIK", 1),
        ("SetApplyFootIK", 2),
        ("GetRemoveStartOffset", 1),
        ("SetRemoveStartOffset", 2),
    ] {
        forward(
            vm,
            e,
            C,
            &format!("INTERNAL_CALL_{name}"),
            n,
            "UnityEngine.Animations.AnimationClipPlayable",
            &format!("{name}Internal"),
        );
    }
    on(
        vm,
        e,
        C,
        &["INTERNAL_CALL_GetSpeed"],
        1,
        true,
        |_, vm, a| Ok(Some(Value::F32(playable(vm, &a[0], |p| p.speed as f32)?))),
    );
    on(
        vm,
        e,
        C,
        &["INTERNAL_CALL_SetSpeed"],
        2,
        true,
        |_, vm, a| {
            let speed = f32_arg(&a[1])?;
            playable(vm, &a[0], |p| p.speed = f64::from(speed))?;
            Ok(None)
        },
    );
    controller(vm, e);
}

pub(super) fn controller(vm: &mut Runtime, e: &Shared) {
    const OLD: &str = "UnityEngine.Experimental.Director.AnimatorControllerPlayable";
    const NEW: &str = "UnityEngine.Animations.AnimatorControllerPlayable";
    forward(vm, e, OLD, "StringToHash", 1, NEW, "StringToHash");
    for (n, names) in [
        (
            1,
            "GetAnimatorControllerInternal GetLayerCountInternal GetParameterCountInternal GetParametersArrayInternal",
        ),
        (
            2,
            "IsParameterControlledByCurveString IsParameterControlledByCurveID GetBoolID GetBoolString GetCurrentAnimatorClipInfoInternal GetFloatID GetFloatString GetIntegerID GetIntegerString GetLayerIndexInternal GetLayerNameInternal GetLayerWeightInternal GetNextAnimatorClipInfoInternal IsInTransitionInternal ResetTriggerID ResetTriggerString ResolveHashInternal SetTriggerID SetTriggerString",
        ),
        (
            3,
            "GetAnimatorClipInfoCountInternal HasStateInternal SetBoolID SetBoolString SetFloatID SetFloatString SetIntegerID SetIntegerString SetLayerWeightInternal",
        ),
        (4, "PlayInFixedTimeInternal PlayInternal"),
        (
            5,
            "CrossFadeInFixedTimeInternal CrossFadeInternal GetAnimatorClipInfoInternal",
        ),
    ] {
        for name in names.split_whitespace() {
            if e.unity_version.starts_with("5.6.") {
                forward(vm, e, OLD, &format!("INTERNAL_CALL_{name}"), n, NEW, name);
            } else if matches!(name, "GetAnimatorClipInfoCountInternal" | "HasStateInternal" | "PlayInternal") {
                if let Some(cb) = vm.named_callback(NEW, name, n, true) {
                    on(vm, e, OLD, &[name], n, false, move |_, vm, a| cb(vm, &a[1..]));
                }
            } else if name != "GetAnimatorClipInfoInternal" {
                forward(vm, e, OLD, name, n, NEW, name);
            }
        }
    }
}
