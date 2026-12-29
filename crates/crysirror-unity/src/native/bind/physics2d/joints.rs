// SPDX-License-Identifier: MPL-2.0
//! Joint2D, Effector2D and ConstantForce2D properties as serialized state.
//!
//! Constant forces and area effectors run in forces.rs. The joint solver
//! and other effector classes are still missing. For unsupported joints,
//! derived joint readings (angle, speed, reaction) report a joint at rest,
//! and the first use warns that the component is not simulated.
use super::*;
use crate::native::bind::props::{self, P, table};

fn warn_unsimulated(e: &Engine, class: &str) {
    static WARNED: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    let set = WARNED.get_or_init(Default::default);
    if set.lock().is_ok_and(|mut s| s.insert(class.to_owned())) {
        e.warn(format!("{class}: 2D joints are not simulated"));
    }
}

/// Get/set a two- or three-float serialized struct (motors, limits,
/// suspension) as the managed struct `ty`.
fn struct_prop(vm: &mut Runtime, e: &Shared, owner: &'static str, prop: &'static str, ty: &'static str, fields: &'static [&'static str], defaults: &'static [f32]) {
    let get: &'static str = Box::leak(format!("get_{prop}_Injected").into_boxed_str());
    let set: &'static str = Box::leak(format!("set_{prop}_Injected").into_boxed_str());
    on(vm, e, owner, &[get], 1, false, move |e, vm, a| {
        warn_unsimulated(e, owner);
        let id = e.world()?.id(&a[0])?;
        let values = fields.iter().zip(defaults).map(|(f, d)| props::get_num(e, id, f, f64::from(*d)).map(|v| v as f32)).collect::<R<Vec<_>>>()?;
        let v = e.layouts.make(vm, ty, &values)?;
        crate::native::math::put(vm, &a[1], v)?;
        Ok(None)
    });
    on(vm, e, owner, &[set], 1, false, move |e, vm, a| {
        warn_unsimulated(e, owner);
        let id = e.world()?.id(&a[0])?;
        let values = e.layouts.read(vm, ty, &a[1])?;
        props::update_fields(e, id, |f| {
            for (path, v) in fields.iter().zip(values) {
                props::set_field(f, path, managed::Value::Float(f64::from(v)));
            }
        })?;
        Ok(None)
    });
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.unity_version.starts_with("5.0.") || e.unity_version.starts_with("5.1.") {
        props::table(vm,e,"UnityEngine.AreaEffector2D",&[("forceDirection","m_ForceAngle",P::Float(0.))]);
    }
    if e.unity_version.starts_with("5.0.") {
        props::table(vm,e,"UnityEngine.PlatformEffector2D",&[("sideAngleVariance","m_SideAngleVariance",P::Float(0.))]);
    }
    props::table(vm, e, "UnityEngine.Collider2D", &[
        ("usedByEffector", "m_UsedByEffector", P::Bool(false)),
        ("isTrigger", "m_IsTrigger", P::Bool(false)),
    ]);
    const INF: f32 = f32::INFINITY;
    let tables: &[(&'static str, &[(&'static str, &'static str, P)])] = &[
        ("UnityEngine.Joint2D", &[
            ("connectedBody", "m_ConnectedRigidBody", P::Object),
            ("enableCollision", "m_EnableCollision", P::Bool(false)),
            ("breakForce", "m_BreakForce", P::Float(INF)),
            ("breakTorque", "m_BreakTorque", P::Float(INF)),
            ("breakAction", "m_BreakAction", P::Int(3)),
        ]),
        ("UnityEngine.AnchoredJoint2D", &[
            ("anchor", "m_Anchor", P::Vec2([0.0, 0.0])),
            ("connectedAnchor", "m_ConnectedAnchor", P::Vec2([0.0, 0.0])),
            ("autoConfigureConnectedAnchor", "m_AutoConfigureConnectedAnchor", P::Bool(true)),
        ]),
        ("UnityEngine.DistanceJoint2D", &[
            ("autoConfigureDistance", "m_AutoConfigureDistance", P::Bool(true)),
            ("distance", "m_Distance", P::Float(1.0)),
            ("maxDistanceOnly", "m_MaxDistanceOnly", P::Bool(false)),
        ]),
        ("UnityEngine.FixedJoint2D", &[
            ("dampingRatio", "m_DampingRatio", P::Float(0.0)),
            ("frequency", "m_Frequency", P::Float(0.0)),
        ]),
        ("UnityEngine.FrictionJoint2D", &[
            ("maxForce", "m_MaxForce", P::Float(1.0)),
            ("maxTorque", "m_MaxTorque", P::Float(1.0)),
        ]),
        ("UnityEngine.HingeJoint2D", &[
            ("useMotor", "m_UseMotor", P::Bool(false)),
            ("useLimits", "m_UseLimits", P::Bool(false)),
        ]),
        ("UnityEngine.RelativeJoint2D", &[
            ("maxForce", "m_MaxForce", P::Float(10000.0)),
            ("maxTorque", "m_MaxTorque", P::Float(10000.0)),
            ("correctionScale", "m_CorrectionScale", P::Float(0.3)),
            ("autoConfigureOffset", "m_AutoConfigureOffset", P::Bool(true)),
            ("linearOffset", "m_LinearOffset", P::Vec2([0.0, 0.0])),
            ("angularOffset", "m_AngularOffset", P::Float(0.0)),
            ("target", "m_LinearOffset", P::Vec2([0.0, 0.0])),
        ]),
        ("UnityEngine.SliderJoint2D", &[
            ("autoConfigureAngle", "m_AutoConfigureAngle", P::Bool(true)),
            ("angle", "m_Angle", P::Float(0.0)),
            ("useMotor", "m_UseMotor", P::Bool(false)),
            ("useLimits", "m_UseLimits", P::Bool(false)),
        ]),
        ("UnityEngine.SpringJoint2D", &[
            ("autoConfigureDistance", "m_AutoConfigureDistance", P::Bool(true)),
            ("distance", "m_Distance", P::Float(1.0)),
            ("dampingRatio", "m_DampingRatio", P::Float(0.0)),
            ("frequency", "m_Frequency", P::Float(1.0)),
        ]),
        ("UnityEngine.TargetJoint2D", &[
            ("anchor", "m_Anchor", P::Vec2([0.0, 0.0])),
            ("target", "m_Target", P::Vec2([0.0, 0.0])),
            ("autoConfigureTarget", "m_AutoConfigureTarget", P::Bool(true)),
            ("maxForce", "m_MaxForce", P::Float(1000.0)),
            ("dampingRatio", "m_DampingRatio", P::Float(1.0)),
            ("frequency", "m_Frequency", P::Float(5.0)),
        ]),
        ("UnityEngine.WheelJoint2D", &[("useMotor", "m_UseMotor", P::Bool(false))]),
        ("UnityEngine.Effector2D", &[
            ("useColliderMask", "m_UseColliderMask", P::Bool(true)),
            ("colliderMask", "m_ColliderMask", P::Mask(-1)),
        ]),
        ("UnityEngine.AreaEffector2D", &[
            ("forceAngle", "m_ForceAngle", P::Float(0.0)),
            ("useGlobalAngle", "m_UseGlobalAngle", P::Bool(false)),
            ("forceMagnitude", "m_ForceMagnitude", P::Float(0.0)),
            ("forceVariation", "m_ForceVariation", P::Float(0.0)),
            ("drag", "m_Drag", P::Float(0.0)),
            ("angularDrag", "m_AngularDrag", P::Float(0.0)),
            // Named after the solver's term from 6000.4.
            ("linearDamping", "m_Drag", P::Float(0.0)),
            ("angularDamping", "m_AngularDrag", P::Float(0.0)),
            ("forceTarget", "m_ForceTarget", P::Int(1)),
        ]),
        ("UnityEngine.BuoyancyEffector2D", &[
            ("surfaceLevel", "m_SurfaceLevel", P::Float(0.0)),
            ("density", "m_Density", P::Float(2.0)),
            ("linearDrag", "m_LinearDrag", P::Float(1.0)),
            ("angularDrag", "m_AngularDrag", P::Float(1.0)),
            ("linearDamping", "m_LinearDrag", P::Float(1.0)),
            ("angularDamping", "m_AngularDrag", P::Float(1.0)),
            ("flowAngle", "m_FlowAngle", P::Float(0.0)),
            ("flowMagnitude", "m_FlowMagnitude", P::Float(0.0)),
            ("flowVariation", "m_FlowVariation", P::Float(0.0)),
        ]),
        ("UnityEngine.PlatformEffector2D", &[
            ("useOneWay", "m_UseOneWay", P::Bool(true)),
            ("useOneWayGrouping", "m_UseOneWayGrouping", P::Bool(false)),
            ("useSideFriction", "m_UseSideFriction", P::Bool(false)),
            ("useSideBounce", "m_UseSideBounce", P::Bool(false)),
            ("surfaceArc", "m_SurfaceArc", P::Float(180.0)),
            ("sideArc", "m_SideArc", P::Float(1.0)),
            ("rotationalOffset", "m_RotationalOffset", P::Float(0.0)),
        ]),
        ("UnityEngine.PointEffector2D", &[
            ("forceMagnitude", "m_ForceMagnitude", P::Float(0.0)),
            ("forceVariation", "m_ForceVariation", P::Float(0.0)),
            ("distanceScale", "m_DistanceScale", P::Float(1.0)),
            ("drag", "m_Drag", P::Float(0.0)),
            ("angularDrag", "m_AngularDrag", P::Float(0.0)),
            // Named after the solver's term from 6000.4.
            ("linearDamping", "m_Drag", P::Float(0.0)),
            ("angularDamping", "m_AngularDrag", P::Float(0.0)),
            ("forceSource", "m_ForceSource", P::Int(0)),
            ("forceTarget", "m_ForceTarget", P::Int(1)),
            ("forceMode", "m_ForceMode", P::Int(0)),
        ]),
        ("UnityEngine.SurfaceEffector2D", &[
            ("speed", "m_Speed", P::Float(0.0)),
            ("speedVariation", "m_SpeedVariation", P::Float(0.0)),
            ("forceScale", "m_ForceScale", P::Float(0.1)),
            ("useContactForce", "m_UseContactForce", P::Bool(false)),
            ("useFriction", "m_UseFriction", P::Bool(true)),
            ("useBounce", "m_UseBounce", P::Bool(false)),
        ]),
        ("UnityEngine.ConstantForce2D", &[
            ("force", "m_Force", P::Vec2([0.0, 0.0])),
            ("relativeForce", "m_RelativeForce", P::Vec2([0.0, 0.0])),
            ("torque", "m_Torque", P::Float(0.0)),
        ]),
    ];
    for (owner, props_) in tables {
        table(vm, e, owner, props_);
    }
    struct_prop(vm, e, "UnityEngine.HingeJoint2D", "motor", "UnityEngine.JointMotor2D", &["m_Motor.m_MotorSpeed", "m_Motor.m_MaximumMotorTorque"], &[0.0, 10000.0]);
    struct_prop(vm, e, "UnityEngine.HingeJoint2D", "limits", "UnityEngine.JointAngleLimits2D", &["m_AngleLimits.m_LowerAngle", "m_AngleLimits.m_UpperAngle"], &[0.0, 359.0]);
    struct_prop(vm, e, "UnityEngine.SliderJoint2D", "motor", "UnityEngine.JointMotor2D", &["m_Motor.m_MotorSpeed", "m_Motor.m_MaximumMotorTorque"], &[0.0, 10000.0]);
    struct_prop(vm, e, "UnityEngine.SliderJoint2D", "limits", "UnityEngine.JointTranslationLimits2D", &["m_TranslationLimits.m_LowerTranslation", "m_TranslationLimits.m_UpperTranslation"], &[0.0, 0.0]);
    struct_prop(vm, e, "UnityEngine.WheelJoint2D", "motor", "UnityEngine.JointMotor2D", &["m_Motor.m_MotorSpeed", "m_Motor.m_MaximumMotorTorque"], &[0.0, 10000.0]);
    struct_prop(vm, e, "UnityEngine.WheelJoint2D", "suspension", "UnityEngine.JointSuspension2D", &["m_Suspension.m_DampingRatio", "m_Suspension.m_Frequency", "m_Suspension.m_Angle"], &[0.7, 2.0, 90.0]);

    // ---- Derived readings of an unsolved joint: at rest ----
    const J: &str = "UnityEngine.Joint2D";
    on(vm, e, J, &["get_attachedRigidbody"], 0, false, |e, _, a| {
        let w = e.world()?;
        let go = w.owner(w.id(&a[0])?)?;
        let body = w.go(go)?.components.iter().copied().find(|&c| w.obj(c).is_ok_and(|o| o.class == CLASS_RIGIDBODY_2D));
        Ok(Some(w.wrapper_opt(body)))
    });
    on(vm, e, J, &["get_reactionForce_Injected"], 1, false, |e, vm, a| { warn_unsimulated(e, J); e.layouts.put_vec2(vm, &a[1], Vec2::ZERO)?; Ok(None) });
    on(vm, e, J, &["GetReactionForce_Injected"], 2, false, |e, vm, a| { warn_unsimulated(e, J); e.layouts.put_vec2(vm, &a[2], Vec2::ZERO)?; Ok(None) });
    on(vm, e, J, &["get_reactionTorque"], 0, false, |e, _, _| { warn_unsimulated(e, J); Ok(Some(Value::F32(0.0))) });
    on(vm, e, J, &["GetReactionTorque"], 1, false, |e, _, _| { warn_unsimulated(e, J); Ok(Some(Value::F32(0.0))) });
    for owner in ["UnityEngine.HingeJoint2D", "UnityEngine.SliderJoint2D", "UnityEngine.WheelJoint2D", "UnityEngine.FixedJoint2D"] {
        for name in ["get_jointAngle", "get_jointSpeed", "get_jointTranslation", "get_jointLinearSpeed", "get_referenceAngle"] {
            on(vm, e, owner, &[name], 0, false, move |e, _, _| { warn_unsimulated(e, owner); Ok(Some(Value::F32(0.0))) });
        }
        // JointLimitState2D.Inactive.
        on(vm, e, owner, &["get_limitState"], 0, false, |_, _, _| Ok(Some(Value::I32(0))));
        for name in ["GetMotorTorque", "GetMotorForce"] {
            on(vm, e, owner, &[name], 1, false, move |e, _, _| { warn_unsimulated(e, owner); Ok(Some(Value::F32(0.0))) });
        }
    }
    // Effector capability flags by effector type: (requires a collider,
    // designed for trigger colliders, designed for non-trigger colliders).
    let flags = |e: &Engine, v: &Value| -> R<(bool, bool, bool)> {
        let w = e.world()?;
        let class = w.obj(w.id(v)?)?.class;
        // AreaEffector2D 249, PointEffector2D 250, BuoyancyEffector2D 253 act
        // on triggers; PlatformEffector2D 251 and SurfaceEffector2D 252 on
        // solid colliders.
        Ok(match class {
            251 | 252 => (true, false, true),
            _ => (true, true, false),
        })
    };
    on(vm, e, "UnityEngine.Effector2D", &["get_requiresCollider"], 0, false, move |e, _, a| Ok(boolean(flags(e, &a[0])?.0)));
    on(vm, e, "UnityEngine.Effector2D", &["get_designedForTrigger"], 0, false, move |e, _, a| Ok(boolean(flags(e, &a[0])?.1)));
    on(vm, e, "UnityEngine.Effector2D", &["get_designedForNonTrigger"], 0, false, move |e, _, a| Ok(boolean(flags(e, &a[0])?.2)));
}
