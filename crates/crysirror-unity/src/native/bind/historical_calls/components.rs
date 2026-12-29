// SPDX-License-Identifier: MPL-2.0
//! Component, animation, physics and asset calls of 1.x–5.6.
use super::*;
use crate::native::host;
use crate::native::math::f32_arg;

const RB2: &str = "UnityEngine.Rigidbody2D";
const C2: &str = "UnityEngine.Collider2D";
const P2: &str = "UnityEngine.Physics2D";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if release(&e.unity_version) == 1 {
        lattice_settings(vm, e);
    }
    physics2d(vm, e);
    animator(vm, e);
    animation(vm, e);
    camera(vm, e);
    audio(vm, e);
    raycast_collider(vm, e);
    others(vm, e);
}

fn physics2d(vm: &mut Runtime, e: &Shared) {
    for (name, arity) in [("GetIgnoreLayerCollision", 2), ("IgnoreLayerCollision", 3), ("GetLayerCollisionMask", 1), ("SetLayerCollisionMask", 2)] {
        let internal: &'static str = match name {
            "GetIgnoreLayerCollision" => "GetIgnoreLayerCollision_Internal",
            "IgnoreLayerCollision" => "IgnoreLayerCollision_Internal",
            "GetLayerCollisionMask" => "GetLayerCollisionMask_Internal",
            _ => "SetLayerCollisionMask_Internal",
        };
        alias(vm, e, (P2, name, arity, STATIC), (P2, internal, arity, STATIC), same);
    }
    // These returned the struct; `on` adapts the out operand.
    alias(vm, e, (P2, "INTERNAL_CALL_Distance", 3, STATIC), (P2, "Distance_Internal_Injected", 3, STATIC), same);
    alias(vm, e, (RB2, "INTERNAL_CALL_Distance", 3, STATIC), (RB2, "Distance_Internal_Injected", 2, INSTANCE), same);
    alias(vm, e, (P2, "INTERNAL_CALL_Internal_IsTouching", 3, STATIC), (P2, "IsTouching_TwoCollidersWithFilter_Injected", 3, STATIC), same);
    alias(vm, e, (P2, "INTERNAL_CALL_IsTouching", 2, STATIC), (P2, "IsTouching_SingleColliderWithFilter_Injected", 2, STATIC), same);
    for owner in [C2, RB2] {
        alias(vm, e, (owner, "INTERNAL_CALL_Internal_IsTouching", 3, STATIC), (owner, "IsTouching_OtherColliderWithFilter_Injected", 2, INSTANCE), same);
        alias(vm, e, (owner, "INTERNAL_CALL_IsTouching", 2, STATIC), (owner, "IsTouching_AnyColliderWithFilter_Injected", 1, INSTANCE), same);
    }
    for (old, new) in [
        ("INTERNAL_CALL_Internal_GetPoint", "GetPoint_Injected"),
        ("INTERNAL_CALL_Internal_GetRelativePoint", "GetRelativePoint_Injected"),
        ("INTERNAL_CALL_Internal_GetVector", "GetVector_Injected"),
        ("INTERNAL_CALL_Internal_GetRelativeVector", "GetRelativeVector_Injected"),
        ("INTERNAL_CALL_Internal_GetPointVelocity", "GetPointVelocity_Injected"),
        ("INTERNAL_CALL_Internal_GetRelativePointVelocity", "GetRelativePointVelocity_Injected"),
    ] {
        alias(vm, e, (RB2, old, 3, STATIC), (RB2, new, 2, INSTANCE), same);
    }
    // 4.3 had no mode operand; 4.5 introduced it with Force (0) as default.
    alias(vm, e, (RB2, "AddTorque", 1, INSTANCE), (RB2, "AddTorque", 2, INSTANCE), push_zero);
    alias(vm, e, (RB2, "INTERNAL_CALL_AddForce", 2, STATIC), (RB2, "AddForce_Injected", 2, INSTANCE), push_zero);
    alias(vm, e, (RB2, "INTERNAL_CALL_AddForceAtPosition", 3, STATIC), (RB2, "AddForceAtPosition_Injected", 3, INSTANCE), push_zero);
    const J: &str = "UnityEngine.Joint2D";
    for (owner, short) in [
        (J, "Joint2D"), ("UnityEngine.DistanceJoint2D", "DistanceJoint2D"),
        ("UnityEngine.HingeJoint2D", "HingeJoint2D"), ("UnityEngine.SpringJoint2D", "SpringJoint2D"),
    ] {
        let custom: &'static str = Box::leak(format!("{short}_CUSTOM_INTERNAL_GetReactionForce").into_boxed_str());
        for name in [custom, "Internal_GetReactionForce"] {
            alias(vm, e, (owner, name, 3, STATIC), (J, "GetReactionForce_Injected", 2, INSTANCE), same);
        }
        alias(vm, e, (owner, "INTERNAL_CALL_GetReactionTorque", 2, STATIC), (J, "GetReactionTorque", 1, INSTANCE), same);
    }
    // Sprite.Create grew a border in 4.5 and a physics-shape flag in 2017.
    const SP: &str = "UnityEngine.Sprite";
    alias(vm, e, (SP, "INTERNAL_CALL_Create", 7, STATIC), (SP, "INTERNAL_CALL_Create", 8, STATIC), push_zero);
    alias(vm, e, (SP, "INTERNAL_CALL_Create", 6, STATIC), (SP, "CreateSprite_Injected", 7, STATIC), push_zero);
}

fn animator(vm: &mut Runtime, e: &Shared) {
    const A: &str = "UnityEngine.Animator";
    // 5.0 moved the IK surface behind `…Internal` names for its pass checks.
    for (old, new, arity) in [
        ("GetIKPositionWeight", "GetIKPositionWeightInternal", 1), ("GetIKRotationWeight", "GetIKRotationWeightInternal", 1),
        ("SetIKPositionWeight", "SetIKPositionWeightInternal", 2), ("SetIKRotationWeight", "SetIKRotationWeightInternal", 2),
        ("SetLookAtWeight", "SetLookAtWeightInternal", 5), ("GetBoneTransform", "GetBoneTransformInternal", 1),
        ("GetBehaviours", "InternalGetBehaviours", 1),
    ] {
        alias(vm, e, (A, old, arity, INSTANCE), (A, new, arity, INSTANCE), same);
    }
    for (old, new, arity) in [
        ("INTERNAL_CALL_GetIKPosition", "INTERNAL_CALL_GetIKPositionInternal", 3), ("INTERNAL_CALL_GetIKRotation", "INTERNAL_CALL_GetIKRotationInternal", 3),
        ("INTERNAL_CALL_SetIKPosition", "INTERNAL_CALL_SetIKPositionInternal", 3), ("INTERNAL_CALL_SetIKRotation", "INTERNAL_CALL_SetIKRotationInternal", 3),
        ("INTERNAL_CALL_SetLookAtPosition", "INTERNAL_CALL_SetLookAtPositionInternal", 2),
    ] {
        alias(vm, e, (A, old, arity, STATIC), (A, new, arity, STATIC), same);
    }
    for (old, new) in [
        ("INTERNAL_get_bodyPosition", "INTERNAL_CALL_GetBodyPositionInternal"), ("INTERNAL_get_bodyRotation", "INTERNAL_CALL_GetBodyRotationInternal"),
        ("INTERNAL_set_bodyPosition", "INTERNAL_CALL_SetBodyPositionInternal"), ("INTERNAL_set_bodyRotation", "INTERNAL_CALL_SetBodyRotationInternal"),
    ] {
        alias(vm, e, (A, old, 1, INSTANCE), (A, new, 2, STATIC), same);
    }
    const O: &str = "UnityEngine.AnimatorOverrideController";
    alias(vm, e, (O, "Internal_CreateAnimationSet", 1, STATIC), (O, "Internal_CreateAnimatorOverrideController", 2, STATIC), |a| a.push(Value::Null));
    alias(vm, e, (O, "Internal_SetClip", 2, INSTANCE), (O, "Internal_SetClip", 3, INSTANCE), |a| a.push(Value::I32(1)));
    alias(vm, e, (O, "Internal_SetDirty", 0, INSTANCE), (O, "SendNotification", 0, INSTANCE), same);
}

fn animation(vm: &mut Runtime, e: &Shared) {
    const A: &str = "UnityEngine.Animation";
    // The private 1.x statics behind the calls 2.0 declared directly.
    for (old, arity, new, new_arity, is_static) in [
        ("Internal_CUSTOM_Stop", 2, "Internal_StopByName", 1, INSTANCE),
        ("Internal_CUSTOM_Rewind", 2, "Internal_RewindByName", 1, INSTANCE),
        ("Internal_Stop", 1, "INTERNAL_CALL_Stop", 1, STATIC),
        ("Internal_Rewind", 1, "INTERNAL_CALL_Rewind", 1, STATIC),
        ("Internal_CUSTOM_Play", 3, "Play", 2, INSTANCE),
        ("Internal_GetState", 2, "GetState", 1, INSTANCE),
        ("Internal_GetStateAtIndex", 2, "GetStateAtIndex", 1, INSTANCE),
        ("Internal_GetStateCount", 1, "GetStateCount", 0, INSTANCE),
    ] {
        alias(vm, e, (A, old, arity, STATIC), (A, new, new_arity, is_static), same);
    }
    // 1.2's mode operand is AnimationPlayMode, whose values are unrelated to
    // PlayMode; 1.6 already passed PlayMode.
    if super::super::framework_before(vm, e, 2).is_some() && !e.unity_version.starts_with("1.2.") {
        alias(vm, e, (A, "Internal_Play", 2, STATIC), (A, "PlayDefaultAnimation", 1, INSTANCE), same);
    }
    // GameObject's animation shortcuts act on its Animation component.
    const GO: &str = "UnityEngine.GameObject";
    let play = vm.named_callback(A, "PlayDefaultAnimation", 1, INSTANCE);
    let stop = vm.named_callback(A, "INTERNAL_CALL_Stop", 1, STATIC)
        .or_else(|| vm.named_callback(A, "Internal_Stop", 1, STATIC))
        .or_else(|| vm.named_callback(A, "Stop", 0, INSTANCE));
    let sample = vm.named_callback("UnityEngine.AnimationClip", "SampleAnimation", 2, INSTANCE)
        .or_else(|| vm.named_callback("UnityEngine.AnimationClip", "INTERNAL_CALL_SampleAnimation", 3, STATIC));
    let component = |e: &crate::native::Engine, go: &Value| -> crate::native::R<Option<Value>> {
        let w = e.world()?;
        let go = w.id(go)?;
        let found = w.go(go)?.components.iter().copied().find(|&c| w.obj(c).is_ok_and(|o| o.class == 111));
        found.map(|id| w.wrapper(id)).transpose()
    };
    if let Some(play) = play {
        for (name, arity, is_static) in [("PlayAnimation", 1, INSTANCE), ("Internal_CUSTOM_PlayAnimation", 2, STATIC), ("Internal_PlayAnimation", 2, STATIC)] {
            let play = play.clone();
            on(vm, e, GO, &[name], arity, is_static, move |e, vm, a| {
                // PlayAnimation(AnimationClip): the operand is the clip, played
                // under its own name.
                let Some(animation) = component(e, &a[0])? else { return Ok(None) };
                if a[1].is_null() {
                    play(vm, &[animation, Value::I32(0)])?;
                    return Ok(None);
                }
                super::super::animation::play_clip(e, vm, &animation, &a[1])?;
                Ok(None)
            });
        }
    }
    if let Some(stop) = stop {
        for (name, arity, is_static) in [("StopAnimation", 0, INSTANCE), ("Internal_CUSTOM_StopAnimation", 1, STATIC)] {
            let stop = stop.clone();
            on(vm, e, GO, &[name], arity, is_static, move |e, vm, a| {
                if let Some(animation) = component(e, &a[0])? {
                    stop(vm, &[animation])?;
                }
                Ok(None)
            });
        }
    }
    if let Some(sample) = sample {
        for (name, arity, is_static) in [("SampleAnimation", 2, INSTANCE), ("Internal_CUSTOM_SampleAnimation", 3, STATIC), ("Internal_SampleAnimation", 3, STATIC)] {
            let sample = sample.clone();
            // (object, clip, time) became (clip, object, time).
            on(vm, e, GO, &[name], arity, is_static, move |_, vm, a| sample(vm, &[a[1].clone(), a[0].clone(), a[2].clone()]));
        }
    }
}

fn camera(vm: &mut Runtime, e: &Shared) {
    const C: &str = "UnityEngine.Camera";
    for (old, new, arity) in [("GetScreenWidth", "get_pixelWidth", 0), ("GetScreenHeight", "get_pixelHeight", 0)] {
        let custom: &'static str = if old == "GetScreenWidth" { "Internal_CUSTOM_GetScreenWidth" } else { "Internal_CUSTOM_GetScreenHeight" };
        for (name, count, is_static) in [(old, arity, INSTANCE), (custom, 1, STATIC)] {
            let Some(shared) = vm.named_callback(C, new, 0, INSTANCE) else { continue };
            if vm.has_any_binding(C, name, count, is_static) { continue; }
            on(vm, e, C, &[name], count, is_static, move |_, vm, a| {
                let size = shared(vm, a)?.ok_or_else(|| host("camera size has no value"))?;
                Ok(Some(Value::F32(match size { Value::I32(n) => n as f32, other => f32_arg(&other)? })))
            });
        }
    }
    alias(vm, e, (C, "Internal_IsOrthoGraphic", 1, STATIC), (C, "get_orthographic", 0, INSTANCE), same);
    alias(vm, e, (C, "Internal_SetIsOrthoGraphic", 2, STATIC), (C, "set_orthographic", 1, INSTANCE), same);
}

fn audio(vm: &mut Runtime, e: &Shared) {
    const S: &str = "UnityEngine.AudioSource";
    for (name, arity, is_static) in [("PlayOneShot", 2, INSTANCE), ("Internal_CUSTOM_PlayOneShot", 3, STATIC)] {
        alias(vm, e, (S, name, arity, is_static), (S, "PlayOneShotHelper", 2, INSTANCE), same);
    }
    // 3.0 returned a new array of the requested length.
    for (name, helper, arity) in [("GetOutputData", "GetOutputDataHelper", 2), ("GetSpectrumData", "GetSpectrumDataHelper", 3)] {
        let Some(shared) = vm.named_callback(S, helper, arity, INSTANCE) else { continue };
        if super::super::framework_before(vm, e, 4).is_none() { continue; }
        on(vm, e, S, &[name], arity, INSTANCE, move |_, vm, a| {
            let count = usize::try_from(a[1].as_i32()?).ok().filter(|n| *n <= 1 << 16).ok_or_else(|| host("invalid audio sample count"))?;
            let ty = vm.builtin("System.Single");
            let array = vm.new_array(ty, vec![Value::F32(0.0); count])?;
            let _root = vm.root(array)?;
            let mut args = a.to_vec();
            args[1] = Value::Object(array);
            shared(vm, &args)?;
            Ok(Some(Value::Object(array)))
        });
    }
}

/// The 1.x–4.x wheel-less ray collider: serialized `m_Center`, `m_Length`.
fn raycast_collider(vm: &mut Runtime, e: &Shared) {
    use crate::native::bind::props;
    const R: &str = "UnityEngine.RaycastCollider";
    if super::super::framework_before(vm, e, 5).is_none() {
        return;
    }
    for (name, arity, is_static) in [("get_length", 0, INSTANCE), ("Internal_GetLength", 1, STATIC)] {
        on(vm, e, R, &[name], arity, is_static, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            Ok(Some(Value::F32(props::get_num(e, id, "m_Length", 1.0)? as f32)))
        });
    }
    for (name, arity, is_static) in [("set_length", 1, INSTANCE), ("Internal_SetLength", 2, STATIC)] {
        on(vm, e, R, &[name], arity, is_static, |e, _, a| {
            let id = e.world()?.id(&a[0])?;
            let v = f64::from(f32_arg(&a[1])?);
            props::update_fields(e, id, |f| props::set_field(f, "m_Length", crate::managed::Value::Float(v)))?;
            Ok(None)
        });
    }
    on(vm, e, R, &["INTERNAL_get_center"], 1, INSTANCE, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let c = props::get_floats(e, id, "m_Center", &[0.0; 3])?;
        e.layouts.put_vec3(vm, &a[1], glam::Vec3::new(c[0], c[1], c[2]))?;
        Ok(None)
    });
    on(vm, e, R, &["INTERNAL_set_center"], 1, INSTANCE, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        let c = e.layouts.vec3(vm, &a[1])?;
        props::update_fields(e, id, |f| props::set_field(f, "m_Center", crate::managed::Value::Floats(c.to_array().to_vec())))?;
        Ok(None)
    });
    alias(vm, e, (R, "Internal_GetCenter", 1, STATIC), (R, "get_center", 0, INSTANCE), same);
    alias(vm, e, (R, "Internal_SetCenter", 2, STATIC), (R, "set_center", 1, INSTANCE), same);
}

fn others(vm: &mut Runtime, e: &Shared) {
    const SM: &str = "UnityEngine.SkinnedMeshRenderer";
    alias(vm, e, (SM, "INTERNAL_get_localBounds", 1, INSTANCE), (SM, "GetLocalAABB_Injected", 1, INSTANCE), same);
    alias(vm, e, (SM, "INTERNAL_set_localBounds", 1, INSTANCE), (SM, "SetLocalAABB_Injected", 1, INSTANCE), same);
    const LOD: &str = "UnityEngine.LODGroup";
    alias(vm, e, (LOD, "SetLODS", 1, INSTANCE), (LOD, "SetLODs", 1, INSTANCE), same);
    // As in the 5.5 and 2017 players: positions are editor data.
    on(vm, e, "UnityEngine.LightProbeGroup", &["set_probePositions"], 1, INSTANCE, |_, _, _| Ok(None));
    const CR: &str = "UnityEngine.CanvasRenderer";
    alias(vm, e, (CR, "GetMaterial", 0, INSTANCE), (CR, "GetMaterial", 1, INSTANCE), push_zero);
    alias(vm, e, (CR, "SplitIndiciesStreamsInternal", 2, STATIC), (CR, "SplitIndicesStreamsInternal", 2, STATIC), same);
    // Through 5.6 vertices had two UV sets.
    for (name, extra) in [("SplitUIVertexStreamsInternal", 0), ("CreateUIVertexStreamInternal", 1)] {
        alias(vm, e, (CR, name, 7 + extra, STATIC), (CR, name, 9 + extra, STATIC), |a| {
            a.insert(5, Value::Null);
            a.insert(6, Value::Null);
        });
    }
    for nav in ["UnityEngine.NavMesh", "UnityEngine.AI.NavMesh"] {
        let Some(shared) = vm.named_callback("UnityEngine.AI.NavMesh", "CalculateTriangulation_Injected", 1, STATIC)
            .or_else(|| vm.named_callback("UnityEngine.NavMesh", "CalculateTriangulation_Injected", 1, STATIC)) else { break };
        on(vm, e, nav, &["TriangulateInternal"], 3, STATIC, move |e, vm, a| {
            let ty = e.managed_type(vm, "UnityEngine.AI.NavMeshTriangulation")?;
            let v = super::super::early_wrappers::call_with_out(vm, &ty, &[], |vm, args| shared(vm, args))?
                .ok_or_else(|| host("NavMesh triangulation has no value"))?;
            for (field, out) in ["vertices", "indices", "areas"].into_iter().zip(a) {
                let value = super::super::extras::get_field(vm, &v, field)
                    .or_else(|error| if field == "areas" { super::super::extras::get_field(vm, &v, "layers") } else { Err(error) })?;
                crate::native::math::put(vm, out, value)?;
            }
            Ok(None)
        });
    }
}

// The original Managed get/set methods forward to Internal_*_DATAPROP
// and access individual fields of class 150. This is component state,
// independent of the lattice force solver and vertex deformation.
fn lattice_settings(vm: &mut Runtime, e: &Shared) {
    use crate::managed::Value as Field;
    use crate::native::{
        bind::{core, props},
        classes::LATTICE,
        world::Kind,
    };
    for (property, field) in [
        ("elasticity", "m_Elasticity"),
        ("snapBack", "m_SnapBack"),
        ("floorSnapBack", "m_FloorSnapBack"),
        ("snapFallOff", "m_SnapFallOff"),
        ("baseSize", "m_BaseSize"),
        ("midSize", "m_MidSize"),
        ("topSize", "m_TopSize"),
    ] {
        on(
            vm,
            e,
            LATTICE,
            &[&format!("get_{property}")],
            0,
            false,
            move |e, _, a| {
                let id = e.world()?.id(&a[0])?;
                let value = props::with_fields(e, id, |fields, _| props::num(fields.get(field)))?
                    .ok_or_else(|| host(format!("missing lattice field {field}")))?;
                Ok(Some(Value::F32(value as f32)))
            },
        );
        on(
            vm,
            e,
            LATTICE,
            &[&format!("set_{property}")],
            1,
            false,
            move |e, _, a| {
                let id = e.world()?.id(&a[0])?;
                let value = f32_arg(&a[1])?;
                props::update_fields(e, id, |fields| {
                    props::set_field(fields, field, Field::Float(value.into()))
                })?;
                Ok(None)
            },
        );
    }
    on(vm, e, LATTICE, &["get_enabled"], 0, false, |e, _, a| {
        let w = e.world()?;
        let Kind::Component(c) = &w.obj(w.id(&a[0])?)?.kind else {
            return Err(host("expected GooLattice"));
        };
        Ok(boolean(c.enabled))
    });
    on(vm, e, LATTICE, &["set_enabled"], 1, false, |e, vm, a| {
        let id = e.world()?.id(&a[0])?;
        core::set_behaviour_enabled(e, vm, id, bool_arg(&a[1])?, true)?;
        Ok(None)
    });
}
