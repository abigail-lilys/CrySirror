// SPDX-License-Identifier: MPL-2.0
//! Small Unity 6 additions with no earlier counterpart: component state,
//! diagnostics of a retail player, name formatting and format queries.
use super::*;
use super::props::{P, table};
use crate::native::{host, math::{boolean, f32_arg}};

const STATIC: bool = true;

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if !e.since(2023, 1) {
        return;
    }
    table(vm, e, "UnityEngine.Animation", &[("updateMode", "m_UpdateMode", P::Int(0))]);
    table(vm, e, "UnityEngine.HingeJoint2D", &[("useConnectedAnchor", "m_UseConnectedAnchor", P::Bool(true))]);
    // Editor preview state scripts may still set.
    table(vm, e, "UnityEngine.Camera", &[
        ("renderCloudsInSceneView", "crysirror.sceneClouds", P::Bool(true)),
        ("useInteractiveLightBakingData", "crysirror.interactiveBaking", P::Bool(false)),
    ]);
    diagnostics(vm, e);
    for name in ["DrawLineListInternal", "DrawLineStrip"] {
        for arity in [1, 2] {
            on(vm, e, "UnityEngine.Gizmos", &[name], arity, STATIC, |_, _, _| Ok(None));
        }
    }
    on(vm, e, "UnityEngine.NameFormatter", &["FormatVariableName"], 1, STATIC, |e, vm, a| {
        let name = if a[0].is_null() { String::new() } else { String::from_utf16_lossy(&vm.string_value(&a[0])?) };
        e.string(vm, &nicified(&name))
    });
    // MSAA of the back buffer is a request; the presented image has one sample.
    on(vm, e, "UnityEngine.Screen", &["GetMSAASamples"], 0, STATIC, |_, _, _| Ok(Some(Value::I32(1))));
    on(vm, e, "UnityEngine.Screen", &["SetMSAASamples"], 1, STATIC, |e, _, a| {
        if a[0].as_i32()? > 1 {
            e.warn("Screen.SetMSAASamples: the back buffer keeps one sample");
        }
        Ok(None)
    });
    on(vm, e, "UnityEngine.Texture", &["SetStreamingTextureMaterialDebugPropertiesWithSlot"], 1, STATIC, |_, _, _| Ok(None));
    on(vm, e, "UnityEngine.GUIStyle", &["Internal_CleanupAllTextGenerator"], 0, STATIC, |_, _, _| Ok(None));
    on(vm, e, "UnityEngine.GUIStyle", &["Internal_DestroyTextGenerator"], 1, STATIC, |_, _, _| Ok(None));
    on(vm, e, "UnityEngine.GUIUtility", &["set_pixelsPerPoint"], 1, STATIC, |_, _, a| match f32_arg(&a[0])? {
        1. => Ok(None),
        scale => Err(host(format!("GUIUtility.pixelsPerPoint {scale}"))),
    });
    on(vm, e, "UnityEngine.PhysicsScene", &["ReleasePhysicsSceneSimulationBuffers_Internal"], 1, STATIC, |_, _, _| Ok(None));
    const CONTEXT: &str = "UnityEngine.Rendering.ScriptableRenderContext";
    on(vm, e, CONTEXT, &["PushDisableApiRenderers", "PopDisableApiRenderers"], 0, STATIC, |_, _, _| Ok(None));
}

/// A release player has no validation layers, startup log or switches.
fn diagnostics(vm: &mut Runtime, e: &Shared) {
    const DEBUG: &str = "UnityEngine.Debug";
    on(vm, e, DEBUG, &["CheckIntegrity"], 1, STATIC, |e, vm, _| e.string(vm, ""));
    on(vm, e, DEBUG, &["IsValidationLevelEnabled"], 1, STATIC, |_, _, _| Ok(boolean(false)));
    for (name, element) in [("RetrieveStartupLogs", "UnityEngine.Debug/StartupLog"), ("get_diagnosticSwitches", "UnityEngine.DiagnosticSwitch")] {
        on(vm, e, DEBUG, &[name], 0, STATIC, move |e, vm, _| {
            let ty = e.managed_type(vm, element)?;
            Ok(Some(Value::Object(vm.new_array(ty, Vec::new())?)))
        });
    }
}

/// `ObjectNames.NicifyVariableName`: drop `m_`, `_` and `k` prefixes, then
/// split words at capitals.
fn nicified(name: &str) -> String {
    let name = name.strip_prefix("m_").unwrap_or(name).trim_start_matches('_');
    let mut chars: Vec<char> = name.chars().collect();
    if chars.len() > 1 && chars[0] == 'k' && chars[1].is_uppercase() {
        chars.remove(0);
    }
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
            continue;
        }
        let before = chars[i - 1];
        let word = c.is_uppercase() && (!before.is_uppercase() || chars.get(i + 1).is_some_and(|n| n.is_lowercase()));
        let number = c.is_ascii_digit() && !before.is_ascii_digit();
        if (word || number) && before != ' ' {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

#[test]
fn variable_names_split_into_words() {
    for (from, to) in [("m_PlayerHealth", "Player Health"), ("kMaxCount", "Max Count"), ("_speed", "Speed"), ("useHDRColor", "Use HDR Color"), ("", "")] {
        assert_eq!(nicified(from), to);
    }
}
