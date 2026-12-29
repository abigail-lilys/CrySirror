// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::math::{bool_arg, boolean};
const ANIM: &str = "UnityEngine.Animation";
const STATE: &str = "UnityEngine.AnimationState";
fn component(e: &Engine, vm: &mut Runtime, v: &Value) -> R<i32> {
    let id = e.world()?.id(v)?;
    ensure_component(e, vm, id)?;
    Ok(id)
}
fn key(vm: &mut Runtime, v: &Value) -> R<isize> {
    match vm.get_field(v.as_object()?, "m_Ptr")? {
        Value::NativeInt(p) if p != 0 => Ok(p),
        _ => Err(host("released AnimationState")),
    }
}
fn name_key(e: &Engine, id: i32, name: &str) -> R<Option<isize>> {
    Ok(e.animators()?.legacy.components[&id]
        .names
        .get(name)
        .copied())
}
fn owner_state(e: &Engine, k: isize) -> R<State> {
    e.animators()?
        .legacy
        .states
        .get(&k)
        .cloned()
        .ok_or_else(|| host("released AnimationState"))
}
fn wrapper(r: &Registry, k: Option<isize>) -> Value {
    k.and_then(|k| r.states.get(&k))
        .and_then(|s| s.wrapper.as_ref()).map_or(Value::Null, |w| Value::Object(w.object()))
}
fn queue(e: &Engine, vm: &mut Runtime, source: isize, how: i32, mode: i32, fade: f32) -> R<Value> {
    let mut s = owner_state(e, source)?;
    let ty = e.managed_type(vm, STATE)?;
    let obj = vm.new_object(&ty)?;
    let mut a = e.animators()?;
    let r = &mut a.legacy;
    let k = r
        .next
        .checked_add(1)
        .ok_or_else(|| host("AnimationState handle overflow"))?;
    vm.set_field(obj, "m_Ptr", Value::NativeInt(k))?;
    s.wrapper = Some(vm.root(obj)?);
    s.enabled = false;
    s.temporary = true;
    s.fade = None;
    s.rewind();
    let id = s.owner;
    let layer = s.layer;
    r.next = k;
    r.states.insert(k, s);
    let c = r
        .components
        .get_mut(&id)
        .ok_or_else(|| host("released Animation component"))?;
    let waiting = how == 0
        && (!c.queue.is_empty()
            || c.order
                .iter()
                .any(|p| r.states[p].enabled && (mode == 4 || r.states[p].layer == layer)));
    c.order.push(k);
    if waiting {
        c.queue.push_back((k, mode, fade));
    } else {
        r.play(k, mode, fade);
    }
    Ok(Value::Object(obj))
}

pub(in super::super) fn install(vm: &mut Runtime, e: &Shared) {
    use crate::native::bind::props::P;
    props::table(
        vm,
        e,
        ANIM,
        &[
            ("clip", "m_Animation", P::Object),
            ("playAutomatically", "m_PlayAutomatically", P::Bool(true)),
            ("wrapMode", "m_WrapMode", P::Int(0)),
            ("animatePhysics", "m_AnimatePhysics", P::Bool(false)),
        ],
    );
    culling::install(vm, e);
    // In the three player versions the obsolete component bounds are a global
    // empty box. Both accessors validate the receiver, and the setter returns
    // without storing. AnimationClip.localBounds is a separate, writable API.
    // Getter RVAs: EC 0x805480, AI 0x856a90, KKS 0x0ab530.
    on(
        vm,
        e,
        ANIM,
        &["INTERNAL_get_localBounds"],
        1,
        false,
        |e, vm, a| {
            e.world()?.id(&a[0])?;
            let bounds = e.managed_type(vm, "UnityEngine.Bounds")?;
            let empty = vm.default_value(&bounds)?;
            crate::native::math::put(vm, &a[1], empty)?;
            Ok(None)
        },
    );
    on(
        vm,
        e,
        ANIM,
        &["INTERNAL_set_localBounds"],
        1,
        false,
        |e, _, a| {
            e.world()?.id(&a[0])?;
            Ok(None)
        },
    );
    on(vm, e, ANIM, &["GetState"], 1, false, |e, vm, a| {
        let id = component(e, vm, &a[0])?;
        let name = text(vm, &a[1])?;
        let r = e.animators()?;
        Ok(Some(wrapper(
            &r.legacy,
            r.legacy.components[&id].names.get(&name).copied(),
        )))
    });
    on(vm, e, ANIM, &["GetStateAtIndex"], 1, false, |e, vm, a| {
        let id = component(e, vm, &a[0])?;
        let index = a[1].as_i32()?;
        let r = e.animators()?;
        let k = usize::try_from(index)
            .ok()
            .and_then(|i| r.legacy.components[&id].order.get(i))
            .copied();
        Ok(Some(wrapper(&r.legacy, k)))
    });
    // The native player counts source clips (+0x1f8) separately from live
    // named/queued states (+0xa0), including multiple states of one clip.
    for (name, clips) in [("GetStateCount", false), ("GetClipCount", true)] {
        on(vm, e, ANIM, &[name], 0, false, move |e, vm, a| {
            let id = component(e, vm, &a[0])?;
            let guard = e.animators()?;
            let r = &guard.legacy;
            let order = &r.components[&id].order;
            let n = if clips {
                order
                    .iter()
                    .filter_map(|k| r.states.get(k))
                    .filter(|s| !s.temporary)
                    .map(|s| s.clip)
                    .collect::<HashSet<_>>()
                    .len()
            } else {
                order.len()
            };
            Ok(Some(Value::I32(n as i32)))
        });
    }
    on(
        vm,
        e,
        ANIM,
        &["INTERNAL_CALL_SyncLayer"],
        2,
        true,
        |e, vm, a| {
            let id = component(e, vm, &a[0])?;
            e.animators()?
                .legacy
                .components
                .get_mut(&id)
                .unwrap()
                .sync_layers
                .insert(a[1].as_i32()?);
            Ok(None)
        },
    );
    on(vm, e, ANIM, &["get_isPlaying"], 0, false, |e, vm, a| {
        let id = component(e, vm, &a[0])?;
        let r = e.animators()?;
        Ok(boolean(
            r.legacy.components[&id]
                .order
                .iter()
                .any(|k| r.legacy.states[k].enabled),
        ))
    });
    on(vm, e, ANIM, &["IsPlaying"], 1, false, |e, vm, a| {
        let id = component(e, vm, &a[0])?;
        let name = text(vm, &a[1])?;
        let r = e.animators()?;
        Ok(boolean(r.legacy.components[&id].order.iter().any(|k| {
            let s = &r.legacy.states[k];
            s.enabled && s.name == name
        })))
    });
    if e.unity_version.starts_with("1.2.") {
        on(vm, e, ANIM, &["Internal_CUSTOM_GetClip"], 2, true, |e, vm, a| {
            let id = component(e, vm, &a[0])?;
            let Some(k) = name_key(e, id, &text(vm, &a[1])?)? else {
                return Ok(Some(Value::Null));
            };
            let clip = owner_state(e, k)?.clip;
            Ok(Some(e.world()?.wrapper(clip)?))
        });
    }
    for (n, default, explicit) in [
        ("Play", false, false), ("PlayDefaultAnimation", true, false),
        ("Internal_Play", true, true), ("Internal_PlayNamed", false, true),
        ("Internal_CUSTOM_Play", false, true)
    ] {
        let arity = (if default { 1 } else { 2 }) + usize::from(explicit);
        if explicit && !declared_extern(vm, e, ANIM, n, arity) {
            continue;
        }
        on(
            vm,
            e,
            ANIM,
            &[n],
            arity,
            explicit,
            move |e, vm, a| {
                let id = component(e, vm, &a[0])?;
                let k = if default {
                    let clip = props::object_id(e, vm, id, "m_Animation")?;
                    let r = e.animators()?;
                    r.legacy.components[&id]
                        .order
                        .iter()
                        .copied()
                        .find(|k| Some(r.legacy.states[k].clip) == clip)
                } else {
                    name_key(e, id, &text(vm, &a[1])?)?
                };
                if let Some(k) = k {
                    let mode = a.last().unwrap().as_i32()?;
                    let mut guard = e.animators()?;
                    let r = &mut guard.legacy;
                    if e.unity_version.starts_with("1.2.") {
                        // AnimationPlayMode { Stop, Queue, Mix } precedes PlayMode.
                        match mode {
                            0 => {
                                r.components.get_mut(&id).unwrap().queue.clear();
                                r.play(k, 4, 0.);
                            }
                            1 => {
                                let c = r.components.get_mut(&id).unwrap();
                                if !c.queue.is_empty() || c.order.iter().any(|key| r.states[key].enabled) {
                                    c.queue.push_back((k, 4, 0.));
                                } else {
                                    r.play(k, 4, 0.);
                                }
                            }
                            2 => {
                                let s = r.states.get_mut(&k).unwrap();
                                if !s.enabled { s.rewind(); }
                                s.fade_to(1., 0.);
                            }
                            _ => return Err(host("unknown AnimationPlayMode")),
                        }
                    } else {
                        r.play(k, mode, 0.);
                    }
                }
                Ok(boolean(k.is_some()))
            },
        );
    }
    on(vm, e, ANIM, &["CrossFade"], 3, false, |e, vm, a| {
        let id = component(e, vm, &a[0])?;
        if let Some(k) = name_key(e, id, &text(vm, &a[1])?)? {
            e.animators()?
                .legacy
                .play(k, a[3].as_i32()?, f32_arg(&a[2])?);
        }
        Ok(None)
    });
    on(vm, e, ANIM, &["Blend"], 3, false, |e, vm, a| {
        let id = component(e, vm, &a[0])?;
        if let Some(k) = name_key(e, id, &text(vm, &a[1])?)? {
            let mut r = e.animators()?;
            let s = r.legacy.states.get_mut(&k).unwrap();
            if !s.enabled {
                s.weight = 0.;
            }
            s.fade_to(f32_arg(&a[2])?, f32_arg(&a[3])?);
        }
        Ok(None)
    });
    for (name, fade) in [("PlayQueued", false), ("CrossFadeQueued", true)] {
        on(
            vm,
            e,
            ANIM,
            &[name],
            if fade { 4 } else { 3 },
            false,
            move |e, vm, a| {
                let id = component(e, vm, &a[0])?;
                let Some(k) = name_key(e, id, &text(vm, &a[1])?)? else {
                    return Ok(Some(Value::Null));
                };
                let i = if fade { 3 } else { 2 };
                queue(
                    e,
                    vm,
                    k,
                    a[i].as_i32()?,
                    a[i + 1].as_i32()?,
                    if fade { f32_arg(&a[2])? } else { 0. },
                )
                .map(Some)
            },
        );
    }
    for (name, named, stop, static_call) in [
        ("Internal_Stop", false, true, true),
        ("Internal_Rewind", false, false, true),
        ("Internal_CUSTOM_Stop", true, true, true),
        ("Internal_CUSTOM_Rewind", true, false, true),
        ("INTERNAL_CALL_Stop", false, true, true),
        ("Stop", false, true, false),
        ("INTERNAL_CALL_Rewind", false, false, true),
        ("Rewind", false, false, false),
        ("Internal_RewindByName", true, false, false),
        ("Internal_StopByName", true, true, false),
        ("StopNamed", true, true, false),
        ("RewindNamed", true, false, false),
    ] {
        // Only replace native entries: the ordinary Stop/Rewind wrappers in
        // older assemblies forward to INTERNAL_CALL_* in managed IL.
        // From 2023 the generated wrappers are bound themselves.
        let generated = crate::native::bind::generated_wrappers::applies(&e.unity_version) && matches!(name, "Stop" | "Rewind" | "StopNamed" | "RewindNamed");
        if !generated && !declared_extern(vm, e, ANIM, name, usize::from(named) + usize::from(static_call)) {
            continue;
        }
        on(
            vm,
            e,
            ANIM,
            &[name],
            usize::from(named) + usize::from(static_call),
            static_call,
            move |e, vm, a| {
                let id = component(e, vm, &a[0])?;
                let name = if named { Some(text(vm, &a[1])?) } else { None };
                let mut guard = e.animators()?;
                let r = &mut guard.legacy;
                let c = r.components.get_mut(&id).unwrap();
                if stop {
                    c.queue
                        .retain(|(k, _, _)| name.as_ref().is_some_and(|n| r.states[k].name != *n));
                }
                for k in &c.order {
                    let s = r.states.get_mut(k).unwrap();
                    if name.as_ref().is_none_or(|n| s.name == *n) {
                        if stop {
                            s.stop();
                        } else {
                            s.rewind();
                        }
                    }
                }
                Ok(None)
            },
        );
    }
    on(
        vm,
        e,
        ANIM,
        &["INTERNAL_CALL_Sample"],
        1,
        true,
        |e, vm, a| {
            let id = component(e, vm, &a[0])?;
            sample(e, vm, id, 0.)?;
            Ok(None)
        },
    );
    on(vm, e, ANIM, &["AddClip"], 5, false, |e, vm, a| {
        let id = component(e, vm, &a[0])?;
        let clip = e.world()?.id(&a[1])?;
        let name = text(vm, &a[2])?;
        add(
            e,
            vm,
            id,
            clip,
            name,
            Some((a[3].as_i32()?, a[4].as_i32()?, bool_arg(&a[5])?)),
        )?;
        Ok(None)
    });
    for (name, by_name) in [("RemoveClip", false), ("RemoveClip2", true)] {
        on(vm, e, ANIM, &[name], 1, false, move |e, vm, a| {
            let id = component(e, vm, &a[0])?;
            let named = if by_name {
                Some(text(vm, &a[1])?)
            } else {
                None
            };
            let clip = if by_name {
                None
            } else {
                e.world()?.try_id(&a[1])
            };
            let mut guard = e.animators()?;
            let r = &mut guard.legacy;
            let keys = r.components[&id].order.clone();
            for k in keys {
                let s = &r.states[&k];
                if named.as_ref() == Some(&s.name) || clip == Some(s.clip) {
                    r.remove(vm, k)?;
                }
            }
            Ok(None)
        });
    }
    on(
        vm,
        e,
        STATE,
        &["AddMixingTransform"],
        2,
        false,
        |e, vm, a| {
            let k = key(vm, &a[0])?;
            let tr = e.world()?.id(&a[1])?;
            e.world()?.tr(tr)?;
            let recursive = bool_arg(&a[2])?;
            e.animators()?
                .legacy
                .states
                .get_mut(&k)
                .ok_or_else(|| host("released AnimationState"))?
                .mixing
                .insert(tr, recursive);
            Ok(None)
        },
    );
    on(
        vm,
        e,
        STATE,
        &["RemoveMixingTransform"],
        1,
        false,
        |e, vm, a| {
            let k = key(vm, &a[0])?;
            let tr = e.world()?.id(&a[1])?;
            e.animators()?
                .legacy
                .states
                .get_mut(&k)
                .ok_or_else(|| host("released AnimationState"))?
                .mixing
                .remove(&tr);
            Ok(None)
        },
    );
    for p in [
        "enabled",
        "blendMode",
        "weight",
        "time",
        "normalizedTime",
        "speed",
        "normalizedSpeed",
        "length",
        "layer",
        "wrapMode",
        "name",
        "clip",
    ] {
        let get = format!("get_{p}");
        on(vm, e, STATE, &[&get], 0, false, move |e, vm, a| {
            let s = owner_state(e, key(vm, &a[0])?)?;
            let len = s.length();
            Ok(Some(match p {
                "enabled" => Value::I32(i32::from(s.enabled)),
                "weight" => Value::F32(s.weight),
                "blendMode" => Value::I32(i32::from(s.additive)),
                "time" => Value::F32(s.time),
                "normalizedTime" => Value::F32(if len == 0. { 0. } else { s.time / len }),
                "speed" => Value::F32(s.speed),
                "normalizedSpeed" => Value::F32(if len == 0. { 0. } else { s.speed / len }),
                "length" => Value::F32(len),
                "layer" => Value::I32(s.layer),
                "wrapMode" => Value::I32(s.wrap),
                "name" => return e.string(vm, &s.name),
                "clip" => e.world()?.wrapper(s.clip)?,
                _ => unreachable!(),
            }))
        });
        if matches!(p, "length" | "clip") {
            continue;
        }
        let set = format!("set_{p}");
        on(vm, e, STATE, &[&set], 1, false, move |e, vm, a| {
            let k = key(vm, &a[0])?;
            let mut guard = e.animators()?;
            let r = &mut guard.legacy;
            let s = r
                .states
                .get_mut(&k)
                .ok_or_else(|| host("released AnimationState"))?;
            match p {
                "enabled" => {
                    let enabled = bool_arg(&a[1])?;
                    if enabled != s.enabled {
                        s.culled_elapsed = 0.;
                    }
                    s.enabled = enabled;
                }
                "weight" => s.weight = f32_arg(&a[1])?,
                "blendMode" => {
                    s.additive = match a[1].as_i32()? {
                        0 => false,
                        1 => true,
                        _ => return Err(host("invalid AnimationBlendMode")),
                    }
                }
                "time" => s.time = f32_arg(&a[1])?,
                "normalizedTime" => s.time = f32_arg(&a[1])? * s.length(),
                "speed" => s.speed = f32_arg(&a[1])?,
                "normalizedSpeed" => s.speed = f32_arg(&a[1])? * s.length(),
                "layer" => s.layer = a[1].as_i32()?,
                "wrapMode" => s.wrap = a[1].as_i32()?,
                "name" => {
                    let n = text(vm, &a[1])?;
                    if !s.temporary {
                        let c = r.components.get_mut(&s.owner).unwrap();
                        if c.names.get(&n).is_some_and(|v| *v != k) {
                            return Err(host("duplicate AnimationState name"));
                        }
                        c.names.remove(&s.name);
                        c.names.insert(n.clone(), k);
                    }
                    s.name = n;
                }
                _ => unreachable!(),
            }
            Ok(None)
        });
    }
    on(
        vm,
        e,
        "UnityEngine.AnimationClip",
        &["SampleAnimation"],
        4,
        true,
        |e, vm, a| {
            let go = e.world()?.id(&a[0])?;
            let cl = e.world()?.id(&a[1])?;
            let mode = a[3].as_i32()?;
            sample_clip(e,vm,go,cl,f32_arg(&a[2])?,mode)?;
            Ok(None)
        },
    );
}
fn declared_extern(vm: &Runtime, e: &Engine, owner: &str, name: &str, n: usize) -> bool {
    let Ok(t) = e.managed_type(vm, owner) else {
        return false;
    };
    let Ok(a) = vm.assembly(t.assembly) else {
        return false;
    };
    let Ok(d) = a.type_def(t.token) else {
        return false;
    };
    d.methods
        .iter()
        .filter_map(|x| a.method(*x).ok())
        .any(|m| m.name == name && m.signature.params.len() == n && m.body.is_none())
}
