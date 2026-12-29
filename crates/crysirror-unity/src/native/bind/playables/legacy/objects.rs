// SPDX-License-Identifier: MPL-2.0
//! 5.2 and 5.3 use reference-type Playables with a finalizer and an
//! identity assigned in IL before native construction.
use super::*;
use crate::native::bind::animation;
const CTRL: &str = "UnityEngine.Experimental.Director.AnimatorControllerPlayable";

pub(super) fn lookup(e: &Engine, vm: &Runtime, h: isize) -> R<Value> {
    if h == 0 {
        return Ok(Value::Null);
    }
    let gfx = e.gfx()?;
    let Some(obj) = gfx.early_director.objects.get(&h) else {
        return Ok(Value::Null);
    };
    Ok(obj
        .upgrade(&vm.heap)?
        .map_or(Value::Null, |r| Value::Object(r.object())))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    on(vm, e, NODE, &["GenerateUniqueId"], 0, false, |e, _, _| {
        let mut g = e.gfx()?;
        let id = &mut g.early_director.unique;
        *id = id
            .checked_add(1)
            .ok_or_else(|| host("playable unique ID exhausted"))?;
        Ok(Some(Value::I32(*id)))
    });
    on(
        vm,
        e,
        NODE,
        &["GetUniqueIDInternal"],
        0,
        false,
        |_, vm, a| {
            let id = playable(vm, &a[0], |p| p.props.get("uid").cloned())?;
            let Some(kinds::Prop::I32(id)) = id else {
                return Err(host("playable identity missing"));
            };
            Ok(Some(Value::I32(id)))
        },
    );
    for (owner, n) in [
        (NODE, 0),
        ("UnityEngine.Experimental.Director.AnimationPlayable", 0),
        (
            "UnityEngine.Experimental.Director.AnimationMixerPlayable",
            0,
        ),
        (CLIP, 1),
        (CTRL, 1),
    ] {
        on(
            vm,
            e,
            owner,
            &["InstantiateEnginePlayable"],
            n,
            false,
            move |e, vm, a| {
                let o = a[0].as_object()?;
                let uid = vm.get_field(o, "m_UniqueId")?.as_i32()?;
                let g = graph(e)?;
                let h = if owner == CTRL {
                    animation::create_controller_node(e, g, &a[1])?
                } else {
                    create_playable(g)?
                };
                {
                    let mut t = tables()?;
                    let p = t.playables.get_mut(&h).ok_or_else(|| kinds::invalid(h))?;
                    p.props.insert("uid".to_owned(), kinds::Prop::I32(uid));
                    if owner == CLIP {
                        let clip = if a[1].is_null() {
                            None
                        } else {
                            Some(Arc::new(vm.root(a[1].as_object()?)?))
                        };
                        p.kind = Some("UnityEngine.Animations.AnimationClipPlayable");
                        p.props.insert("clip".to_owned(), kinds::Prop::Obj(clip));
                    } else if owner.ends_with(".AnimationMixerPlayable") {
                        p.kind = Some("UnityEngine.Animations.AnimationMixerPlayable");
                    }
                }
                vm.set_field(o, "m_Ptr", Value::NativeInt(h))?;
                e.gfx()?
                    .early_director
                    .objects
                    .insert(h, vm.heap.downgrade(o)?);
                Ok(None)
            },
        );
    }
    on(
        vm,
        e,
        NODE,
        &["ReleaseEnginePlayable"],
        0,
        false,
        |e, vm, a| {
            let h = handle(vm, &a[0])?;
            if h != 0 {
                let g = graph(e)?;
                tables()?.remove_nodes(g, h, false)?;
                e.gfx()?.early_director.objects.remove(&h);
                vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(0))?;
            }
            Ok(None)
        },
    );
    on(vm, e, NODE, &["ConnectInternal"], 4, true, |e, vm, a| {
        connect(e, handle(vm, &a[0])?, handle(vm, &a[1])?, a)
    });
    on(vm, e, NODE, &["DisconnectInternal"], 2, true, |_, vm, a| {
        let h = handle(vm, &a[0])?;
        let port = a[1].as_i32()?;
        if port < 0 {
            return Err(host("negative playable input"));
        }
        tables()?.disconnect(h, port as usize);
        Ok(None)
    });
    on(vm, e, NODE, &["ClearInputs"], 0, false, |_, vm, a| {
        let h = handle(vm, &a[0])?;
        tables()?.resize_ports(h, 0, true)?;
        Ok(None)
    });
    for (name, n, inputs) in [
        ("GetInput", 1, true),
        ("GetOutput", 1, false),
        ("GetInputs", 0, true),
        ("GetOutputs", 0, false),
        ("GetInputsInternal", 1, true),
        ("GetOutputsInternal", 1, false),
    ] {
        on(vm, e, NODE, &[name], n, false, move |e, vm, a| {
            let ids = playable(vm, &a[0], |p| {
                if inputs {
                    p.inputs.iter().map(|x| x.0).collect()
                } else {
                    p.outputs.clone()
                }
            })?;
            if n == 1 && !name.ends_with("Internal") {
                return Ok(Some(lookup(
                    e,
                    vm,
                    ids.get(a[1].as_i32()? as usize).copied().unwrap_or(0),
                )?));
            }
            let items = ids
                .into_iter()
                .map(|h| lookup(e, vm, h))
                .collect::<R<Vec<_>>>()?;
            if n == 1 {
                vm.list_assign(a[1].as_object()?, items)?;
                return Ok(None);
            }
            let ty = e.managed_type(vm, NODE)?;
            Ok(Some(Value::Object(vm.new_array(ty, items)?)))
        });
    }
    for (name, n, dest) in [
        ("get_inputCount", 0, "GetInputCount"),
        ("get_outputCount", 0, "GetOutputCount"),
        ("get_state", 0, "GetPlayState"),
        ("get_time", 0, "GetTime"),

        ("GetInputWeightInternal", 1, "GetInputWeightFromIndex"),
    ] {
        if let Some(cb) = vm.named_callback(HANDLE, &format!("{dest}_Injected"), n + 1, true) {
            on(vm, e, NODE, &[name], n, false, move |_, vm, a| cb(vm, a));
        }
    }
    on(vm, e, NODE, &["set_state"], 1, false, set_play_state);
    on(vm, e, NODE, &["set_time"], 1, false, set_time);
    on(
        vm,
        e,
        NODE,
        &["SetInputWeightInternal"],
        2,
        false,
        |_, vm, a| {
            let i = a[1].as_i32()? as usize;
            let w = f32_arg(&a[2])?;
            Ok(boolean(playable(vm, &a[0], |p| {
                if let Some(x) = p.inputs.get_mut(i) {
                    x.1 = w;
                    true
                } else {
                    false
                }
            })?))
        },
    );
    on(vm, e, CLIP, &["get_clip"], 0, false, |_, vm, a| {
        Ok(Some(playable(vm, &a[0], |p| match p.props.get("clip") {
            Some(kinds::Prop::Obj(Some(o))) => Value::Object(o.object()),
            _ => Value::Null,
        })?))
    });
    on(vm, e, CLIP, &["get_speed"], 0, false, |_, vm, a| {
        Ok(Some(Value::F32(playable(vm, &a[0], |p| p.speed as f32)?)))
    });
    on(vm, e, CLIP, &["set_speed"], 1, false, |_, vm, a| {
        let f = f32_arg(&a[1])?;
        playable(vm, &a[0], |p| p.speed = f64::from(f))?;
        Ok(None)
    });
    on(vm, e, PLAYER, &["PlayInternal"], 2, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let h = handle(vm, &a[1])?;
        let time = playable(vm, &a[1], |p| p.time)?;
        let mut gfx = e.gfx()?;
        let player = gfx.early_director.players.entry(id).or_default();
        player.root = h;
        player.time = time;
        Ok(None)
    });
    experimental::forward(
        vm,
        e,
        CTRL,
        "StringToHash",
        1,
        animation::ACP,
        "StringToHash",
    );
    for (n, names) in [
        (
            0,
            "get_animatorController get_layerCount get_parameterCount get_parameters",
        ),
        (
            1,
            "GetBoolID GetBoolString GetFloatID GetFloatString GetIntegerID GetIntegerString GetLayerIndex GetLayerName GetLayerWeight IsInTransition ResetTriggerID ResetTriggerString ResolveHash SetTriggerID SetTriggerString IsParameterControlledByCurveString IsParameterControlledByCurveID GetCurrentAnimatorClipInfo GetNextAnimatorClipInfo GetCurrentAnimatorStateInfo GetNextAnimatorStateInfo GetAnimatorTransitionInfo",
        ),
        (
            2,
            "HasState SetBoolID SetBoolString SetFloatID SetFloatString SetIntegerID SetIntegerString SetLayerWeight",
        ),
        (3, "Play PlayInFixedTime"),
        (4, "CrossFade CrossFadeInFixedTime"),
    ] {
        for name in names.split_whitespace() {
            let target = match name {
                "get_animatorController" => "GetAnimatorControllerInternal".to_owned(),
                "get_layerCount" => "GetLayerCountInternal".to_owned(),
                "get_parameterCount" => "GetParameterCountInternal".to_owned(),
                "get_parameters" => "GetParametersArrayInternal".to_owned(),
                x if x.ends_with("ID") || x.ends_with("String") => x.to_owned(),
                _ => format!("{name}Internal"),
            };
            let ty = if target.ends_with("StateInfoInternal")
                || target == "GetAnimatorTransitionInfoInternal"
            {
                CTRL
            } else {
                animation::ACP
            };
            if let Some(cb) = vm.named_callback(ty, &target, n + 1, true) {
                on(vm, e, CTRL, &[name], n, false, move |_, vm, a| cb(vm, a));
            }
        }
    }
}
