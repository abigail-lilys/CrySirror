// SPDX-License-Identifier: MPL-2.0
//! Animator members outside pose evaluation: root motion, IK goals and
//! look-at state, target matching, recorder playback, the humanoid avatar
//! bone map and state-machine behaviours.
//!
//! Pose sampling here extracts no root motion, so `deltaPosition` and
//! `deltaRotation` are the identity and `rootPosition`/`rootRotation` are the
//! object's own placement. IK goals are retained as the managed API sees them;
//! no IK pass runs, so `IsInIKPass` is false (OnAnimatorIK is not delivered).
use super::*;
use crate::managed;
use crate::native::math::{boolean, f32_arg};
use glam::{Quat, Vec3};

const ANIMATOR: &str = "UnityEngine.Animator";

#[derive(Clone, Default)]
pub(super) struct Extras {
    vectors: HashMap<u32, Vec3>,
    rotations: HashMap<u32, Quat>,
    goal_position: [Vec3; 4],
    goal_rotation: [Quat; 4],
    goal_position_weight: [f32; 4],
    goal_rotation_weight: [f32; 4],
    look_at: Vec3,
    look_at_weights: [f32; 5],
    recording: bool,
    playback: bool,
    playback_time: f32,
    behaviours: Option<Vec<i32>>,
    /// Explicitly set goals (otherwise a goal is its limb's current pose).
    goal_position_set: [bool; 4],
    goal_rotation_set: [bool; 4],
    hint_position: [Option<Vec3>; 4],
    hint_weight: [f32; 4],
    body_position: Option<Vec3>,
    body_rotation: Option<Quat>,
    recorder_start: Option<f32>,
    recorder_stop: Option<f32>,
}

impl Extras {
    pub(super) fn recorder_active(&self) -> bool {
        self.recording || self.playback
    }
}

fn extras<T>(e: &Engine, id: i32, f: impl FnOnce(&mut Extras) -> T) -> R<T> {
    let mut a = e.animators()?;
    Ok(f(a.extras.entry(id).or_default()))
}

fn goal(v: &Value) -> R<usize> {
    let g = v.as_i32()?;
    usize::try_from(g).ok().filter(|&g| g < 4).ok_or_else(|| host(format!("invalid AvatarIKGoal {g}")))
}

/// Avatar data of the Animator's `m_Avatar`, if it is a humanoid with a
/// complete bone table.
fn avatar(e: &Engine, id: i32) -> R<Option<managed::Fields>> {
    let (file, ptr) = {
        let w = e.world()?;
        let Kind::Component(c) = &w.obj(id)?.kind else { return Err(host("expected Animator component")) };
        let p = c.fields.pptr("m_Avatar").unwrap_or_default();
        if p.file_id == props::INSTANCE_FILE {
            return Ok(w.objects.get(&(p.path_id as i32)).and_then(|o| match &o.kind {Kind::Asset(a)=>a.fields.clone(),_=>None}));
        }
        let Some(file) = c.file else { return Ok(None) };
        (file, p)
    };
    let mut files = e.files()?;
    let Some(src) = resolve(&mut files, file, ptr)? else { return Ok(None) };
    Ok(Some(files.decode(src).map_err(anyhow_err)?))
}

fn ints(v: Option<&managed::Value>) -> Vec<i64> {
    match v {
        Some(managed::Value::Array(items)) => items.iter().map(|i| props::num(Some(i)).unwrap_or(-1.0) as i64).collect(),
        _ => Vec::new(),
    }
}

/// Whether `animator`'s avatar is humanoid.
pub(super) fn animator_is_human(e: &Engine, animator: i32) -> R<bool> {
    Ok(avatar(e, animator)?.is_some_and(|f| is_human(&f)))
}

fn is_human(avatar: &managed::Fields) -> bool {
    !ints(props::field(avatar, "m_Avatar.m_HumanSkeletonIndexArray")).is_empty()
}

/// Avatar-relative transform path of a human bone, through the human
/// skeleton, the avatar skeleton node hash and the TOS path table.
pub(super) fn bone_path(avatar: &managed::Fields, bone: usize) -> Option<String> {
    let human_index = *ints(props::field(avatar, "m_Avatar.m_Human.data.m_HumanBoneIndex")).get(bone)?;
    let node = *ints(props::field(avatar, "m_Avatar.m_HumanSkeletonIndexArray")).get(usize::try_from(human_index).ok()?)?;
    let hash = *ints(props::field(avatar, "m_Avatar.m_AvatarSkeleton.data.m_ID")).get(usize::try_from(node).ok()?)? as u32;
    let Some(managed::Value::Array(tos)) = props::field(avatar, "m_TOS") else { return None };
    tos.iter().find_map(|pair| match pair {
        managed::Value::Struct(p) => {
            let key = props::num(props::field(p, "first"))? as u32;
            match props::field(p, "second") {
                Some(managed::Value::String(path)) if key == hash => Some(path.clone()),
                _ => None,
            }
        }
        _ => None,
    })
}

/// State-machine behaviours declared by the controller, loaded once per Animator.
fn behaviours(e: &Engine, vm: &mut Runtime, id: i32) -> R<Vec<i32>> {
    if let Some(list) = extras(e, id, |x| x.behaviours.clone())? {
        return Ok(list);
    }
    let mut list = Vec::new();
    if prepare(e, id)? {
        let source = e.animators()?.instances[&id].source;
        let pointers = {
            let files = e.files()?;
            let fields = files.decode(source).map_err(anyhow_err)?;
            match props::field(&fields, "m_StateMachineBehaviours") {
                Some(managed::Value::Array(items)) => items.iter().filter_map(|v| match v {
                    managed::Value::PPtr(p) => Some(*p),
                    _ => None,
                }).collect::<Vec<_>>(),
                _ => Vec::new(),
            }
        };
        for p in pointers {
            if let Some(b) = e.world()?.try_id(&crate::native::loader::load_pptr(e, vm, source.file, p)?) {
                list.push(b);
            }
        }
    }
    extras(e, id, |x| x.behaviours = Some(list.clone()))?;
    Ok(list)
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    legacy_parameters(vm, e);
    props::table(vm, e, ANIMATOR, &[("applyRootMotion", "m_ApplyRootMotion", props::P::Bool(false))]);
    on(vm, e, ANIMATOR, &["get_hasRootMotion"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, ANIMATOR, &["get_gravityWeight"], 0, false, |_, _, _| Ok(Some(Value::F32(0.0))));
    on(vm, e, ANIMATOR, &["get_logWarnings"], 0, false, |_, _, _| Ok(boolean(true)));
    on(vm, e, ANIMATOR, &["get_isInitialized"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(prepare(e, id)?))
    });
    on(vm, e, ANIMATOR, &["get_isHuman"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(avatar(e, id)?.is_some_and(|f| is_human(&f))))
    });
    for name in ["get_deltaPosition_Injected", "INTERNAL_get_deltaPosition"] {
        on(vm, e, ANIMATOR, &[name], 1, false, |e, vm, a| {
            e.layouts.put_vec3(vm, &a[1], Vec3::ZERO)?;
            Ok(None)
        });
    }
    for name in ["get_deltaRotation_Injected", "INTERNAL_get_deltaRotation"] {
        on(vm, e, ANIMATOR, &[name], 1, false, |e, vm, a| {
            e.layouts.put_quat(vm, &a[1], Quat::IDENTITY)?;
            Ok(None)
        });
    }
    for name in ["get_rootPosition_Injected", "get_pivotPosition_Injected", "INTERNAL_get_pivotPosition"] {
        on(vm, e, ANIMATOR, &[name], 1, false, |e, vm, a| {
            let p = {
                let w = e.world()?;
                let tr = w.transform_of(w.owner(w.id(&a[0])?)?)?;
                w.world_position(tr)?
            };
            e.layouts.put_vec3(vm, &a[1], p)?;
            Ok(None)
        });
    }
    on(vm, e, ANIMATOR, &["get_rootRotation_Injected"], 1, false, |e, vm, a| {
        let q = {
            let w = e.world()?;
            let tr = w.transform_of(w.owner(w.id(&a[0])?)?)?;
            w.world_rotation(tr)?
        };
        e.layouts.put_quat(vm, &a[1], q)?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["GetBoneTransformInternal"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let bone = a[1].as_i32()?;
        let Some(avatar) = avatar(e, id)? else { return Ok(Some(Value::Null)) };
        let Some(path) = usize::try_from(bone).ok().and_then(|b| bone_path(&avatar, b)) else { return Ok(Some(Value::Null)) };
        let w = e.world()?;
        let root = w.transform_of(w.owner(id)?)?;
        let found = if path.is_empty() { Some(root) } else { w.find_child(root, &path) };
        Ok(Some(w.wrapper_opt(found)))
    });

    // ---- IK and look-at goals ----
    on(vm, e, ANIMATOR, &["SetGoalPosition_Injected"], 2, false, |e, vm, a| {
        let (id, g, p) = (e.world()?.id(&a[0])?, goal(&a[1])?, e.layouts.vec3(vm, &a[2])?);
        extras(e, id, |x| { x.goal_position[g] = p; x.goal_position_set[g] = true; })
    }.map(|_| None));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_SetIKPositionInternal"], 3, true, |e, vm, a| {
        let (id, g, p) = (e.world()?.id(&a[0])?, goal(&a[1])?, e.layouts.vec3(vm, &a[2])?);
        extras(e, id, |x| { x.goal_position[g] = p; x.goal_position_set[g] = true; })
    }.map(|_| None));
    on(vm, e, ANIMATOR, &["SetGoalRotation_Injected"], 2, false, |e, vm, a| {
        let (id, g, q) = (e.world()?.id(&a[0])?, goal(&a[1])?, e.layouts.quat(vm, &a[2])?);
        extras(e, id, |x| { x.goal_rotation[g] = q; x.goal_rotation_set[g] = true; })
    }.map(|_| None));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_SetIKRotationInternal"], 3, true, |e, vm, a| {
        let (id, g, q) = (e.world()?.id(&a[0])?, goal(&a[1])?, e.layouts.quat(vm, &a[2])?);
        extras(e, id, |x| { x.goal_rotation[g] = q; x.goal_rotation_set[g] = true; })
    }.map(|_| None));
    for (names, rotation) in [(&["SetGoalWeightPosition", "SetIKPositionWeightInternal"][..], false), (&["SetGoalWeightRotation", "SetIKRotationWeightInternal"][..], true)] {
        on(vm, e, ANIMATOR, names, 2, false, move |e, _, a| {
            let (id, g, w) = (e.world()?.id(&a[0])?, goal(&a[1])?, f32_arg(&a[2])?.clamp(0.0, 1.0));
            extras(e, id, |x| if rotation { x.goal_rotation_weight[g] = w } else { x.goal_position_weight[g] = w })?;
            Ok(None)
        });
    }
    on(vm, e, ANIMATOR, &["SetLookAtPositionInternal_Injected"], 1, false, |e, vm, a| {
        let (id, p) = (e.world()?.id(&a[0])?, e.layouts.vec3(vm, &a[1])?);
        extras(e, id, |x| x.look_at = p)
    }.map(|_| None));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_SetLookAtPositionInternal"], 2, true, |e, vm, a| {
        let (id, p) = (e.world()?.id(&a[0])?, e.layouts.vec3(vm, &a[1])?);
        extras(e, id, |x| x.look_at = p)
    }.map(|_| None));
    on(vm, e, ANIMATOR, &["SetLookAtWeightInternal"], 5, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let mut w = [0f32; 5];
        for (i, v) in w.iter_mut().enumerate() {
            *v = f32_arg(&a[i + 1])?.clamp(0.0, 1.0);
        }
        extras(e, id, |x| x.look_at_weights = w)?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["IsInIKPass", "CheckIfInIKPassInternal"], 0, false, |_, _, _| Ok(boolean(false)));

    // ---- Target matching: no matching runs, so none is active ----
    // 2021 added the completeMatch flag.
    for arity in [6, 7] {
        on(vm, e, ANIMATOR, &["MatchTarget_Injected"], arity, false, |e, _, _| {
            e.warn("Animator.MatchTarget: target matching is not evaluated");
            Ok(None)
        });
    }
    on(vm, e, ANIMATOR, &["InterruptMatchTarget"], 1, false, |_, _, _| Ok(None));
    on(vm, e, ANIMATOR, &["get_isMatchingTarget"], 0, false, |_, _, _| Ok(boolean(false)));

    // ---- Recorder: modes and time; recorded frames are not replayed ----
    on(vm, e, ANIMATOR, &["StartRecording"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let start = e.clock()?.time as f32;
        extras(e, id, |x| { x.recording = true; x.playback = false; x.recorder_start = Some(start); x.recorder_stop = None; })?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["StopRecording"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let stop = e.clock()?.time as f32;
        extras(e, id, |x| { x.recording = false; x.recorder_stop = Some(stop); })?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["StartPlayback"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        extras(e, id, |x| { x.playback = true; x.recording = false; x.playback_time = 0.0; })?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["StopPlayback"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        extras(e, id, |x| x.playback = false)?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["get_playbackTime"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::F32(extras(e, id, |x| if x.playback { x.playback_time } else { -1.0 })?)))
    });
    on(vm, e, ANIMATOR, &["set_playbackTime"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let t = f32_arg(&a[1])?;
        extras(e, id, |x| x.playback_time = t)?;
        Ok(None)
    });

    // ---- State-machine behaviours ----
    on(vm, e, ANIMATOR, &["GetBehaviour"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let want = vm.type_of_object(&a[1])?.ok_or_else(|| host("GetBehaviour requires a type"))?;
        for b in behaviours(e, vm, id)? {
            let (wrapper, ty) = { let w = e.world()?; let o = w.obj(b)?; (o.wrapper.object(), o.ty.clone()) };
            if crate::player_resources::derives(vm, &ty, &want).map_err(anyhow_err)? {
                return Ok(Some(Value::Object(wrapper)));
            }
        }
        Ok(Some(Value::Null))
    });
    on(vm, e, ANIMATOR, &["InternalGetBehaviours"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let want = vm.type_of_object(&a[1])?.ok_or_else(|| host("GetBehaviours requires a type"))?;
        let mut found = Vec::new();
        for b in behaviours(e, vm, id)? {
            let (wrapper, ty) = { let w = e.world()?; let o = w.obj(b)?; (o.wrapper.object(), o.ty.clone()) };
            if crate::player_resources::derives(vm, &ty, &want).map_err(anyhow_err)? {
                found.push(Value::Object(wrapper));
            }
        }
        let element = e.managed_type(vm, "UnityEngine.ScriptableObject")?;
        Ok(Some(Value::Object(vm.new_array(element, found)?)))
    });
    // Behaviours of one state: the controller's behaviour ranges by
    // (state full-path hash, layer) index into m_StateMachineBehaviours.
    on(vm, e, ANIMATOR, &["InternalGetBehavioursByKey"], 3, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let (hash, layer) = (a[1].as_i32()? as u32, a[2].as_i32()?);
        let want = vm.type_of_object(&a[3])?.ok_or_else(|| host("GetBehaviours requires a type"))?;
        let all = behaviours(e, vm, id)?;
        let mut found = Vec::new();
        if prepare(e, id)? {
            let source = e.animators()?.instances[&id].source;
            let fields = e.files()?.decode(source).map_err(anyhow_err)?;
            let indices: Vec<usize> = match props::field(&fields, "m_StateMachineBehaviourVectorDescription.m_StateMachineBehaviourIndices") {
                Some(managed::Value::Array(items)) => items.iter().map(|v| props::num(Some(v)).unwrap_or(0.0) as usize).collect(),
                _ => Vec::new(),
            };
            if let Some(managed::Value::Array(ranges)) = props::field(&fields, "m_StateMachineBehaviourVectorDescription.m_StateMachineBehaviourRanges") {
                for r in ranges {
                    let managed::Value::Struct(r) = r else { continue };
                    let key = props::field(r, "first");
                    let state = key.and_then(|k| if let managed::Value::Struct(k) = k { props::num(props::field(k, "m_StateID")) } else { None });
                    let index = key.and_then(|k| if let managed::Value::Struct(k) = k { props::num(props::field(k, "m_LayerIndex")) } else { None });
                    if state.map(|v| v as i64 as u32) != Some(hash) || index.map(|v| v as i32) != Some(layer) {
                        continue;
                    }
                    let start = props::num(props::field(r, "second.m_StartIndex")).unwrap_or(0.0) as usize;
                    let count = props::num(props::field(r, "second.m_Count")).unwrap_or(0.0) as usize;
                    for &k in indices.iter().skip(start).take(count) {
                        let Some(&b) = all.get(k) else { continue };
                        let (wrapper, ty) = { let w = e.world()?; let o = w.obj(b)?; (o.wrapper.object(), o.ty.clone()) };
                        if crate::player_resources::derives(vm, &ty, &want).map_err(anyhow_err)? {
                            found.push(Value::Object(wrapper));
                        }
                    }
                }
            }
        }
        // StateMachineBehaviour[] is also a ScriptableObject[] (2019).
        let element = e.managed_type(vm, "UnityEngine.StateMachineBehaviour")?;
        Ok(Some(Value::Object(vm.new_array(element, found)?)))
    });
    // The graph standing for the Animator's own controller graph.
    for (name, arity, is_static) in [("GetCurrentGraph", 1usize, false), ("INTERNAL_CALL_InternalGetCurrentGraph", 2, true)] {
        on(vm, e, ANIMATOR, &[name], arity, is_static, move |e, vm, a| {
            let id = e.world()?.id(&a[0])?;
            let h = crate::native::bind::playables::owned_graph(id, "Animator", true)?;
            crate::native::bind::playables::put_handle_value(vm, &a[arity], h)?;
            Ok(None)
        });
    }
    on(vm, e, ANIMATOR, &["ClearInternalControllerPlayable"], 0, false, |_, _, _| Ok(None));
    on(vm, e, ANIMATOR, &["EvaluateController"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        super::update(e, vm, id, crate::native::math::f32_arg(&a[1])?)?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["GetStats"], 0, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let text = if prepare(e, id)? {
            let layers = e.animators()?.instances[&id].motion.controller.layers.len();
            let behaviours = behaviours(e, vm, id)?.len();
            format!("Layers: {layers}\nBehaviours: {behaviours}")
        } else {
            String::new()
        };
        Ok(Some(Value::Object(vm.string(&text)?)))
    });
    // Defaults are the values animated channels had when bound; the
    // controller samples write every bound channel, so there is nothing
    // separate to restore.
    on(vm, e, ANIMATOR, &["WriteDefaultValues"], 0, false, |_, _, _| Ok(None));
    install_more(vm, e);
}

/// HumanBodyBones of each AvatarIKGoal (feet, hands) and AvatarIKHint
/// (knees, elbows).
const GOAL_BONES: [usize; 4] = [5, 6, 17, 18];
const HINT_BONES: [usize; 4] = [3, 4, 15, 16];

/// The world transform of a human bone of the Animator's avatar.
fn bone(e: &Engine, id: i32, bone: usize) -> R<Option<(Vec3, Quat)>> {
    let Some(avatar) = avatar(e, id)? else { return Ok(None) };
    let Some(path) = bone_path(&avatar, bone) else { return Ok(None) };
    let w = e.world()?;
    let root = w.transform_of(w.owner(id)?)?;
    let Some(tr) = (if path.is_empty() { Some(root) } else { w.find_child(root, &path) }) else { return Ok(None) };
    Ok(Some((w.world_position(tr)?, w.world_rotation(tr)?)))
}

fn object_pose(e: &Engine, id: i32) -> R<(Vec3, Quat)> {
    let w = e.world()?;
    let tr = w.transform_of(w.owner(id)?)?;
    Ok((w.world_position(tr)?, w.world_rotation(tr)?))
}

fn goal_position(e: &Engine, id: i32, g: usize) -> R<Vec3> {
    let (set, p) = extras(e, id, |x| (x.goal_position_set[g], x.goal_position[g]))?;
    if set {
        return Ok(p);
    }
    Ok(bone(e, id, GOAL_BONES[g])?.map_or(object_pose(e, id)?.0, |b| b.0))
}

fn goal_rotation(e: &Engine, id: i32, g: usize) -> R<Quat> {
    let (set, q) = extras(e, id, |x| (x.goal_rotation_set[g], x.goal_rotation[g]))?;
    if set {
        return Ok(q);
    }
    Ok(bone(e, id, GOAL_BONES[g])?.map_or(object_pose(e, id)?.1, |b| b.1))
}

fn hint_position(e: &Engine, id: i32, h: usize) -> R<Vec3> {
    if let Some(p) = extras(e, id, |x| x.hint_position[h])? {
        return Ok(p);
    }
    Ok(bone(e, id, HINT_BONES[h])?.map_or(object_pose(e, id)?.0, |b| b.0))
}

/// The body (mass centre) is approximated by the hips.
fn body_pose(e: &Engine, id: i32) -> R<(Vec3, Quat)> {
    let (p, q) = extras(e, id, |x| (x.body_position, x.body_rotation))?;
    let fallback = match bone(e, id, 0)? { Some(b) => b, None => object_pose(e, id)? };
    Ok((p.unwrap_or(fallback.0), q.unwrap_or(fallback.1)))
}

fn install_more(vm: &mut Runtime, e: &Shared) {
    // ---- IK goal, hint and body reads ----
    let put_goal_position = |e: &Engine, vm: &mut Runtime, this: &Value, g: &Value, out: &Value| -> R<Option<Value>> {
        let (id, g) = (e.world()?.id(this)?, goal(g)?);
        let p = goal_position(e, id, g)?;
        e.layouts.put_vec3(vm, out, p)?;
        Ok(None)
    };
    on(vm, e, ANIMATOR, &["GetGoalPosition_Injected"], 2, false, move |e, vm, a| put_goal_position(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_GetIKPositionInternal"], 3, true, move |e, vm, a| put_goal_position(e, vm, &a[0], &a[1], &a[2]));
    let put_goal_rotation = |e: &Engine, vm: &mut Runtime, this: &Value, g: &Value, out: &Value| -> R<Option<Value>> {
        let (id, g) = (e.world()?.id(this)?, goal(g)?);
        let q = goal_rotation(e, id, g)?;
        e.layouts.put_quat(vm, out, q)?;
        Ok(None)
    };
    on(vm, e, ANIMATOR, &["GetGoalRotation_Injected"], 2, false, move |e, vm, a| put_goal_rotation(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_GetIKRotationInternal"], 3, true, move |e, vm, a| put_goal_rotation(e, vm, &a[0], &a[1], &a[2]));
    for (names, rotation) in [(&["GetGoalWeightPosition", "GetIKPositionWeightInternal"][..], false), (&["GetGoalWeightRotation", "GetIKRotationWeightInternal"][..], true)] {
        on(vm, e, ANIMATOR, names, 1, false, move |e, _, a| {
            let (id, g) = (e.world()?.id(&a[0])?, goal(&a[1])?);
            Ok(Some(Value::F32(extras(e, id, |x| if rotation { x.goal_rotation_weight[g] } else { x.goal_position_weight[g] })?)))
        });
    }
    let set_hint = |e: &Engine, vm: &mut Runtime, this: &Value, h: &Value, p: &Value| -> R<Option<Value>> {
        let (id, h, p) = (e.world()?.id(this)?, goal(h)?, e.layouts.vec3(vm, p)?);
        extras(e, id, |x| x.hint_position[h] = Some(p))?;
        Ok(None)
    };
    on(vm, e, ANIMATOR, &["SetHintPosition_Injected"], 2, false, move |e, vm, a| set_hint(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_SetIKHintPositionInternal"], 3, true, move |e, vm, a| set_hint(e, vm, &a[0], &a[1], &a[2]));
    let get_hint = |e: &Engine, vm: &mut Runtime, this: &Value, h: &Value, out: &Value| -> R<Option<Value>> {
        let (id, h) = (e.world()?.id(this)?, goal(h)?);
        let p = hint_position(e, id, h)?;
        e.layouts.put_vec3(vm, out, p)?;
        Ok(None)
    };
    on(vm, e, ANIMATOR, &["GetHintPosition_Injected"], 2, false, move |e, vm, a| get_hint(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_GetIKHintPositionInternal"], 3, true, move |e, vm, a| get_hint(e, vm, &a[0], &a[1], &a[2]));
    on(vm, e, ANIMATOR, &["SetHintWeightPosition", "SetIKHintPositionWeightInternal"], 2, false, |e, _, a| {
        let (id, h, w) = (e.world()?.id(&a[0])?, goal(&a[1])?, f32_arg(&a[2])?.clamp(0.0, 1.0));
        extras(e, id, |x| x.hint_weight[h] = w)?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["GetHintWeightPosition", "GetHintWeightPositionInternal"], 1, false, |e, _, a| {
        let (id, h) = (e.world()?.id(&a[0])?, goal(&a[1])?);
        Ok(Some(Value::F32(extras(e, id, |x| x.hint_weight[h])?)))
    });
    let get_body = |e: &Engine, vm: &mut Runtime, this: &Value, out: &Value, rotation: bool| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let (p, q) = body_pose(e, id)?;
        if rotation { e.layouts.put_quat(vm, out, q)? } else { e.layouts.put_vec3(vm, out, p)? }
        Ok(None)
    };
    on(vm, e, ANIMATOR, &["get_bodyPositionInternal_Injected"], 1, false, move |e, vm, a| get_body(e, vm, &a[0], &a[1], false));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_GetBodyPositionInternal"], 2, true, move |e, vm, a| get_body(e, vm, &a[0], &a[1], false));
    on(vm, e, ANIMATOR, &["get_bodyRotationInternal_Injected"], 1, false, move |e, vm, a| get_body(e, vm, &a[0], &a[1], true));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_GetBodyRotationInternal"], 2, true, move |e, vm, a| get_body(e, vm, &a[0], &a[1], true));
    let set_body = |e: &Engine, vm: &mut Runtime, this: &Value, v: &Value, rotation: bool| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        if rotation {
            let q = e.layouts.quat(vm, v)?;
            extras(e, id, |x| x.body_rotation = Some(q))?;
        } else {
            let p = e.layouts.vec3(vm, v)?;
            extras(e, id, |x| x.body_position = Some(p))?;
        }
        Ok(None)
    };
    on(vm, e, ANIMATOR, &["set_bodyPositionInternal_Injected"], 1, false, move |e, vm, a| set_body(e, vm, &a[0], &a[1], false));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_SetBodyPositionInternal"], 2, true, move |e, vm, a| set_body(e, vm, &a[0], &a[1], false));
    on(vm, e, ANIMATOR, &["set_bodyRotationInternal_Injected"], 1, false, move |e, vm, a| set_body(e, vm, &a[0], &a[1], true));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_SetBodyRotationInternal"], 2, true, move |e, vm, a| set_body(e, vm, &a[0], &a[1], true));
    // Bone rotations apply only inside an IK pass, and none runs.
    on(vm, e, ANIMATOR, &["SetBoneLocalRotationInternal_Injected"], 2, false, |_, _, _| Ok(None));
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_SetBoneLocalRotationInternal"], 3, true, |_, _, _| Ok(None));

    // ---- Root motion (2017 forms) and its velocities ----
    let root = |e: &Engine, vm: &mut Runtime, this: &Value, out: &Value, rotation: bool| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let (p, q) = object_pose(e, id)?;
        if rotation { e.layouts.put_quat(vm, out, q)? } else { e.layouts.put_vec3(vm, out, p)? }
        Ok(None)
    };
    on(vm, e, ANIMATOR, &["INTERNAL_get_rootPosition"], 1, false, move |e, vm, a| root(e, vm, &a[0], &a[1], false));
    on(vm, e, ANIMATOR, &["INTERNAL_get_rootRotation"], 1, false, move |e, vm, a| root(e, vm, &a[0], &a[1], true));
    let set_root = |e: &Engine, vm: &mut Runtime, this: &Value, v: &Value, rotation: bool| -> R<Option<Value>> {
        let id = e.world()?.id(this)?;
        let w = e.world()?;
        let tr = w.transform_of(w.owner(id)?)?;
        drop(w);
        if rotation {
            let q = e.layouts.quat(vm, v)?;
            e.world()?.set_world_rotation(tr, q)?;
        } else {
            let p = e.layouts.vec3(vm, v)?;
            e.world()?.set_world_position(tr, p)?;
        }
        Ok(None)
    };
    on(vm, e, ANIMATOR, &["set_rootPosition_Injected", "INTERNAL_set_rootPosition"], 1, false, move |e, vm, a| set_root(e, vm, &a[0], &a[1], false));
    on(vm, e, ANIMATOR, &["set_rootRotation_Injected", "INTERNAL_set_rootRotation"], 1, false, move |e, vm, a| set_root(e, vm, &a[0], &a[1], true));
    // No root motion is extracted, so the animated velocities are zero.
    for name in ["get_velocity_Injected", "INTERNAL_get_velocity", "get_angularVelocity_Injected", "INTERNAL_get_angularVelocity"] {
        on(vm, e, ANIMATOR, &[name], 1, false, |e, vm, a| {
            e.layouts.put_vec3(vm, &a[1], Vec3::ZERO)?;
            Ok(None)
        });
    }
    on(vm, e, ANIMATOR, &["ApplyBuiltinRootMotion"], 0, false, |_, _, _| Ok(None));
    // ---- Target matching (2017 form): not evaluated, as MatchTarget_Injected ----
    on(vm, e, ANIMATOR, &["INTERNAL_CALL_MatchTarget"], 7, true, |e, _, _| {
        e.warn("Animator.MatchTarget: target matching is not evaluated");
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["SetTarget"], 2, false, |_, _, _| Ok(None));
    for (names, rotation) in [(&["get_targetPosition_Injected", "INTERNAL_get_targetPosition"][..], false), (&["get_targetRotation_Injected", "INTERNAL_get_targetRotation"][..], true)] {
        on(vm, e, ANIMATOR, names, 1, false, move |e, vm, a| {
            if rotation { e.layouts.put_quat(vm, &a[1], Quat::IDENTITY)? } else { e.layouts.put_vec3(vm, &a[1], Vec3::ZERO)? }
            Ok(None)
        });
    }
    on(vm, e, ANIMATOR, &["get_isRootPositionOrRotationControlledByCurves"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, ANIMATOR, &["IsBoneTransform"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let Some(target) = e.world()?.try_id(&a[1]) else { return Ok(boolean(false)) };
        let Some(avatar) = avatar(e, id)? else { return Ok(boolean(false)) };
        let w = e.world()?;
        let root = w.transform_of(w.owner(id)?)?;
        let found = (0..55).filter_map(|b| bone_path(&avatar, b)).any(|path| {
            let tr = if path.is_empty() { Some(root) } else { w.find_child(root, &path) };
            tr == Some(target)
        });
        Ok(boolean(found))
    });

    // ---- Recorder times ----
    on(vm, e, ANIMATOR, &["get_recorderStartTime", "GetRecorderStartTime"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::F32(extras(e, id, |x| x.recorder_start.unwrap_or(-1.0))?)))
    });
    on(vm, e, ANIMATOR, &["get_recorderStopTime", "GetRecorderStopTime"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::F32(extras(e, id, |x| x.recorder_stop.unwrap_or(-1.0))?)))
    });
    on(vm, e, ANIMATOR, &["set_recorderStartTime"], 1, false, |e, _, a| {
        let (id, t) = (e.world()?.id(&a[0])?, f32_arg(&a[1])?);
        extras(e, id, |x| x.recorder_start = Some(t))?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["set_recorderStopTime"], 1, false, |e, _, a| {
        let (id, t) = (e.world()?.id(&a[0])?, f32_arg(&a[1])?);
        extras(e, id, |x| x.recorder_stop = Some(t))?;
        Ok(None)
    });
    // AnimatorRecorderMode: Offline 0, Playback 1, Record 2.
    on(vm, e, ANIMATOR, &["get_recorderMode"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(Some(Value::I32(extras(e, id, |x| if x.playback { 1 } else if x.recording { 2 } else { 0 })?)))
    });

    // ---- Serialized settings ----
    props::table(vm, e, ANIMATOR, &[
        ("cullingMode", "m_CullingMode", props::P::Int(0)),
        ("linearVelocityBlending", "m_LinearVelocityBlending", props::P::Bool(false)),
        ("stabilizeFeet", "m_StabilizeFeet", props::P::Bool(false)),
        ("keepAnimatorControllerStateOnDisable", "m_KeepAnimatorControllerStateOnDisable", props::P::Bool(false)),
        // The 2020.3 name of the setting above, and its companion.
        ("keepAnimatorStateOnDisable", "m_KeepAnimatorStateOnDisable", props::P::Bool(false)),
        ("writeDefaultValuesOnDisable", "m_WriteDefaultValuesOnDisable", props::P::Bool(false)),
        ("allowConstantClipSamplingOptimization", "m_AllowConstantClipSamplingOptimization", props::P::Bool(true)),
        ("layersAffectMassCenter", "m_LayersAffectMassCenter", props::P::Bool(false)),
        ("feetPivotActive", "m_FeetPivotActive", props::P::Float(1.0)),
        ("fireEvents", "m_FireEvents", props::P::Bool(true)),
        ("logWarnings", "m_LogWarnings", props::P::Bool(true)),
        ("hasTransformHierarchy", "m_HasTransformHierarchy", props::P::Bool(true)),
        ("avatar", "m_Avatar", props::P::Object),
    ]);
    on(vm, e, ANIMATOR, &["OnCullingModeChanged", "OnUpdateModeChanged"], 0, false, |_, _, _| Ok(None));
    // Pivot between the feet (0.5) when the avatar has no pivot curves.
    on(vm, e, ANIMATOR, &["get_pivotWeight"], 0, false, |_, _, _| Ok(Some(Value::F32(0.5))));
    on(vm, e, ANIMATOR, &["get_isOptimizable"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, ANIMATOR, &["get_humanScale"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let scale = avatar(e, id)?.filter(is_human).and_then(|f| props::num(props::field(&f, "m_Avatar.m_Human.data.m_Scale")));
        Ok(Some(Value::F32(scale.unwrap_or(1.0) as f32)))
    });
    for (name, field) in [("get_leftFeetBottomHeight", "m_Avatar.m_Human.data.m_LeftFootHeight"), ("get_rightFeetBottomHeight", "m_Avatar.m_Human.data.m_RightFootHeight")] {
        on(vm, e, ANIMATOR, &[name], 0, false, move |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let h = avatar(e, id)?.filter(is_human).and_then(|f| props::num(props::field(&f, field)));
            Ok(Some(Value::F32(h.unwrap_or(0.0) as f32)))
        });
    }
    on(vm, e, ANIMATOR, &["get_avatarRoot"], 0, false, |e, _, a| {
        let w = e.world()?;
        let tr = w.transform_of(w.owner(w.id(&a[0])?)?)?;
        Ok(Some(w.wrapper(tr)?))
    });
    // OnAnimatorMove is delivered when a script on the object defines it.
    on(vm, e, ANIMATOR, &["get_supportsOnAnimatorMove"], 0, false, |e, vm, a| {
        let go = { let w = e.world()?; w.owner(w.id(&a[0])?)? };
        let comps = e.world()?.go(go)?.components.clone();
        let receivers = crate::native::lifecycle::receivers(e, vm, "OnAnimatorMove")?;
        Ok(boolean(comps.iter().any(|c| receivers.contains(c))))
    });
}
// The early Animator API pairs by-ref static setters with direct value
// getters. Both the string and integer overloads address the same channel.
fn legacy_parameters(vm: &mut Runtime, e: &Shared) {
    for (setter, getter, rot) in [
        ("INTERNAL_CALL_SetQuaternionString", "GetQuaternionString", true),
        ("INTERNAL_CALL_SetQuaternionID", "GetQuaternionID", true),
        ("INTERNAL_CALL_SetVectorString", "GetVectorString", false),
        ("INTERNAL_CALL_SetVectorID", "GetVectorID", false),
    ] {
        for (name, set) in [(setter, true), (getter, false)] {
            on(vm, e, ANIMATOR, &[name], if set {3} else {1}, set, move |e, vm, a| {
                let id = e.world()?.id(&a[0])?;
                let key = match &a[1] {
                    Value::I32(i) => *i as u32,
                    s => crc32(&text(vm, s)?),
                };
                if set {
                    if rot {
                        let q = e.layouts.quat(vm, &a[2])?;
                        extras(e, id, |x| x.rotations.insert(key, q))?;
                    } else {
                        let v = e.layouts.vec3(vm, &a[2])?;
                        extras(e, id, |x| x.vectors.insert(key, v))?;
                    }
                    Ok(None)
                } else if rot {
                    let q = extras(e, id, |x| x.rotations.get(&key).copied().unwrap_or(Quat::IDENTITY))?;
                    e.layouts.new_quat(vm, q).map(Some)
                } else {
                    let v = extras(e, id, |x| x.vectors.get(&key).copied().unwrap_or_default())?;
                    e.layouts.new_vec3(vm, v).map(Some)
                }
            });
        }
    }
    on(vm, e, ANIMATOR, &["get_isInManagerList"], 0, false, |e, _, a| {
        let w = e.world()?;
        let Kind::Component(c) = &w.obj(w.id(&a[0])?)?.kind else {return Err(host("expected Animator"));};
        Ok(boolean(c.enabled && w.active_in_hierarchy(c.go) && w.go(c.go)?.scene != loader::ASSET_SCENE))
    });
    on(vm, e, ANIMATOR, &["get_animatePhysics"], 0, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        Ok(boolean(props::get_num(e, id, "m_UpdateMode", 0.)? == 1.))
    });
    on(vm, e, ANIMATOR, &["set_animatePhysics"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let mode = i64::from(a[1].as_i32()? != 0);
        props::update_fields(e, id, |f| props::set_field(f, "m_UpdateMode", managed::Value::Int(mode)))?;
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["ForceStateNormalizedTime"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        let time = f32_arg(&a[1])?;
        if prepare(e, id)? {
            let mut state = e.animators()?;
            let inst = state.instances.get_mut(&id).ok_or_else(|| host("Animator released"))?;
            let motion = &inst.motion;
            inst.playback.change_state(&motion.controller, &|i| motion.length(i, &inst.params),
                crate::animator::StateChange {hash: 0, layer: 0, time, fixed_time: false, fade: None}
            ).map_err(anyhow_err)?;
        }
        Ok(None)
    });
    on(vm, e, ANIMATOR, &["IsControlled"], 1, false, |e, _, a| {
        let id = e.world()?.id(&a[0])?;
        if a[1].is_null() || !prepare(e, id)? {return Ok(boolean(false));}
        let (paths, target) = {
            let w = e.world()?;
            let Kind::Component(c) = &w.obj(id)?.kind else {return Err(host("expected Animator"));};
            let Kind::Component(t) = &w.obj(w.id(&a[1])?)?.kind else {return Err(host("expected Transform"));};
            (pose::targets(&w, c.go)?, t.go)
        };
        let state = e.animators()?;
        Ok(boolean(state.instances.get(&id).is_some_and(|inst|
            inst.motion.clips.iter().flatten().any(|clip| clip.bindings.iter()
                .any(|b| paths.get(&b.path) == Some(&target))))))
    });
}
