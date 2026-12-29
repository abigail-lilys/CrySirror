// SPDX-License-Identifier: MPL-2.0
//! Immediate drawing, particle and service calls of 1.x and 2.x whose
//! operand lists later grew.
use super::*;

const GL: &str = "UnityEngine.GL";

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    vertices(vm, e);
    particles(vm, e);
    const N: &str = "UnityEngine.Network";
    // `forceTest` is false when it is left out.
    alias(vm, e, (N, "TestConnectionNAT", 0, STATIC), (N, "TestConnectionNAT", 1, STATIC), push_zero);
    const Z: &str = "UnityEngine.Gizmos";
    // A player has no scene view to draw an icon in.
    for name in ["DrawIcon", "INTERNAL_CALL_DrawIcon"] {
        alias(vm, e, (Z, name, 2, STATIC), (Z, "DrawIcon_Injected", 4, STATIC), same);
    }
    alias(vm, e, (Z, "INTERNAL_CALL_DrawIcon", 3, STATIC), (Z, "DrawIcon_Injected", 4, STATIC), same);
    alias(vm, e, (Z, "Internal_DrawIconCustom", 2, STATIC), (Z, "DrawIcon_Injected", 4, STATIC), same);
    const MB: &str = "UnityEngine.MonoBehaviour";
    alias(vm, e, (MB, "Internal_StartCoroutine_Auto", 2, STATIC), (MB, "StartCoroutine_Auto", 1, INSTANCE), same);
    // The mask 2.0's C# supplies when it is left out is every layer.
    const P: &str = "UnityEngine.Physics";
    alias(vm, e, (P, "Internal_OverlapSphereCustom", 2, STATIC), (P, "INTERNAL_CALL_OverlapSphere", 4, STATIC), |a| a.extend([Value::I32(-1), Value::I32(0)]));
    const HIT: &str = "UnityEngine.RaycastHit";
    alias(vm, e, (HIT, "Internal_CalculateRaycastTexCoord", 5, STATIC), (HIT, "INTERNAL_CALL_CalculateRaycastTexCoord", 6, STATIC), |a| {
        // The later call also receives the hit point, which it ignores.
        a.insert(3, Value::Null);
    });
    // Dropping a wrapper leaves the counted object to its other owner.
    const RC: &str = "UnityEngine.RefCounted";
    on(vm, e, RC, &["Internal_ReleaseRefCounted"], 0, INSTANCE, |_, _, _| Ok(None));
    on(vm, e, RC, &["Internal_ReleaseRefCounted"], 1, STATIC, |_, _, _| Ok(None));
    const APP: &str = "UnityEngine.Application";
    alias(vm, e, (APP, "Internal_Get_Custom_PropAbsoluteUrl", 0, STATIC), (APP, "get_absoluteURL", 0, STATIC), same);
    const PREFS: &str = "UnityEngine.PlayerPrefs";
    for (old, new) in [("SetInt", "TrySetInt"), ("SetFloat", "TrySetFloat"), ("SetString", "TrySetSetString")] {
        if native_entry(vm, engine_module(vm), PREFS, old, 2).is_some()
            && let Some(set) = vm.named_callback(PREFS, new, 2, STATIC)
        {
            on(vm, e, PREFS, &[old], 2, STATIC, move |_, vm, a| {
                set(vm, a)?;
                Ok(None)
            });
        }
    }
    const T: &str = "UnityEngine.Cubemap";
    alias(vm, e, (T, "Apply", 1, INSTANCE), (T, "Apply", 2, INSTANCE), push_zero);
}

/// 1.x suffixes each call with `Custom`; the operands are those of the
/// call without it, or of its scalar form.
fn vertices(vm: &mut Runtime, e: &Shared) {
    for (old, new, arity) in [
        ("Internal_VertexCustom", "INTERNAL_CALL_Vertex", 1),
        ("Internal_TexCoordCustom", "INTERNAL_CALL_TexCoord", 1),
        ("Internal_MultiTexCoordCustom", "INTERNAL_CALL_MultiTexCoord", 2),
        ("Internal_TexCoord2Custom", "TexCoord2", 2),
        ("Internal_MultiTexCoord2Custom", "MultiTexCoord2", 3),
    ] {
        alias(vm, e, (GL, old, arity, STATIC), (GL, new, arity, STATIC), same);
    }
}

fn particles(vm: &mut Runtime, e: &Shared) {
    const PE: &str = "UnityEngine.ParticleEmitter";
    alias(vm, e, (PE, "Internal_Emit2", 2, STATIC), (PE, "Emit2", 1, INSTANCE), same);
    alias(vm, e, (PE, "Internal_Emit3", 6, STATIC), (PE, "Emit3", 5, INSTANCE), same);
    const PR: &str = "UnityEngine.ParticleRenderer";
    alias(vm, e, (PR, "Internal_GetMaxParticleSize", 1, STATIC), (PR, "get_maxParticleSize", 0, INSTANCE), same);
    alias(vm, e, (PR, "Internal_SetMaxParticleSize", 2, STATIC), (PR, "set_maxParticleSize", 1, INSTANCE), same);
}
