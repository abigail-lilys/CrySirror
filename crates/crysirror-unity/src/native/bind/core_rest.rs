// SPDX-License-Identifier: MPL-2.0
//! Remaining core-object internal calls of the 2017.4–2019.4 Windows
//! players that need no subsystem of their own.
//!
//! - Contact points resolve their collider by instance id among the 3D
//!   physics colliders (`null` otherwise).
//! - Players strip static editor flags, so no object is static-batchable
//!   (as `isStatic`); a GameObject's scene culling mask is the default
//!   `1 << 63`.
//! - `Application.Unload` ends the player like `Quit` (a standalone player
//!   is not embedded); `ForceCrash` fails visibly; user authorization
//!   requests complete at once, as `HasUserAuthorization` grants; the
//!   advertising identifier is unavailable on Windows standalone.
//! - No diagnostic switches are registered and there is no console log
//!   file to open; secondary displays have no native window parameters.
use super::props::{self, P};
use super::on;
use crate::managed::Fields;
use crate::native::math::boolean;
use crate::native::{Shared, bind::scenes::Operation, host};
use crysirror_dotnet::clr::{Runtime, Value};

pub(crate) fn install(vm: &mut Runtime, e: &Shared) {
    for (ty, name) in [("UnityEngine.ContactPoint", "ColliderFromInstanceId"), ("UnityEngine.ContactPoint", "GetColliderByInstanceID")] {
        on(vm, e, ty, &[name], 1, true, |e, vm, a| {
            let id = super::entity_ids::decode(vm, &a[0])?;
            let w = e.world()?;
            Ok(Some(w.wrapper_opt(w.physics_colliders.contains(&id).then_some(id))))
        });
    }

    const GO: &str = "UnityEngine.GameObject";
    on(vm, e, GO, &["get_isStaticBatchable"], 0, false, |_, _, _| Ok(boolean(false)));
    on(vm, e, GO, &["get_sceneCullingMask"], 0, false, |_, _, _| Ok(Some(Value::I64(i64::MIN))));

    // The static AsyncOperation finalizer belongs to scenes::install.
    on(vm, e, "UnityEngine.Coroutine", &["ReleaseCoroutine"], 1, true, |e, _, a| {
        let Value::NativeInt(ptr) = a[0] else { return Err(host("Coroutine handle")); };
        crate::native::lifecycle::release_coroutine_handle(e, ptr)?;
        Ok(None)
    });
    for (ty, method) in [("UnityEngine.Coroutine", "ReleaseCoroutine"), ("UnityEngine.AsyncOperation", "InternalDestroy")] {
        on(vm, e, ty, &[method], 0, false, move |e, vm, a| {
            let obj = a[0].as_object()?;
            let field = if ty == "UnityEngine.Coroutine" { "m_Ptr" } else { super::scenes::operation_pointer_field(e, vm) };
            let Value::NativeInt(ptr) = vm.get_field(obj, field)? else { return Err(host("Unity wrapper handle")); };
            if ty == "UnityEngine.Coroutine" {
                crate::native::lifecycle::release_coroutine_handle(e, ptr)?;
            } else {
                crate::native::bind::scenes::release_operation_handle(e, ptr)?;
            }
            vm.set_field(obj, field, Value::NativeInt(0))?;
            Ok(None)
        });
    }

    const A: &str = "UnityEngine.Application";
    on(vm, e, A, &["Unload"], 0, true, |e, _, _| {
        e.settings()?.unload_requested = true;
        Ok(None)
    });
    on(vm, e, A, &["ForceCrash"], 1, true, |_, _, a| Err(host(&format!("Application.ForceCrash({}) requested by the game", a[0].as_i32()?))));
    // 4.0.1 standalone UserAuthorizationManager, RVAs 316810/316740.
    // Grants belong to this guest session and never open a host device.
    let early = matches!(e.unity_version.split('.').next(), Some("3" | "4" | "5"));
    if early {
        on(vm, e, A, &["GetUserAuthorizationRequestMode_Internal"], 0, true, |e, _, _| {
            Ok(Some(Value::I32(super::devices::state(e)?.pending.map_or(0, |p| p.0))))
        });
        on(vm, e, A, &["ReplyToUserAuthorizationRequest"], 2, true, |e, _, a| {
            let reply = a[0].as_i32()? != 0;
            let mut auth = super::devices::state(e)?;
            if let Some((mask, id)) = auth.pending.take() {
                if reply {auth.granted |= mask;}
                drop(auth);
                e.defer_op(id)?;
            }
            Ok(None)
        });
    }
    on(vm, e, A, &["RequestUserAuthorization"], 1, true, move |e, vm, a| {
        let mask = a[0].as_i32()?;
        let (obj, id) = e.new_operation(vm, "UnityEngine.AsyncOperation", Operation::default())?;
        if early {
            let mut auth = super::devices::state(e)?;
            if auth.pending.is_none() && auth.granted & mask != mask {
                auth.pending = Some((mask, id));
                return Ok(Some(Value::Object(obj)));
            }
        }
        e.defer_op(id)?;
        Ok(Some(Value::Object(obj)))
    });
    on(vm, e, A, &["RequestAdvertisingIdentifierAsync"], 1, true, |_, _, _| Ok(boolean(false)));
    // The licence the player was built with (BuildSettings).
    on(vm, e, A, &["HasAdvancedLicense"], 0, true, |e, _, _| {
        let (f, _) = super::auto::static_fields(e, super::auto::BUILD_SETTINGS)?;
        Ok(boolean(f.bool("m_HasPROVersion").unwrap_or(false)))
    });

    if crate::player::legacy5::release(&e.unity_version) {
        on(vm, e, "UnityEngine.Display", &["MultiDisplayLicenseImpl"], 0, true, |e, _, _| {
            let main = {
                let mut files = e.files()?;
                let index = files.player_file("mainData").map_err(crate::native::anyhow_err)?;
                files.files[index].file.clone()
            };
            let flag = crate::player::legacy5::multi_display(&main, &e.unity_version)
                .map_err(crate::native::anyhow_err)?;
            Ok(boolean(flag))
        });
    }

    const D: &str = "UnityEngine.Debug";
    on(vm, e, D, &["GetDiagnosticSwitches"], 1, true, |_, _, _| Ok(None));
    on(vm, e, D, &["GetDiagnosticSwitch"], 1, true, |_, _, _| Ok(Some(Value::Null)));
    on(vm, e, D, &["SetDiagnosticSwitch"], 3, true, |_, vm, a| {
        let name = crate::native::text(vm, &a[0])?;
        Err(host(&format!("no diagnostic switch named {name}")))
    });
    on(vm, e, D, &["OpenConsoleFile"], 0, true, |_, _, _| Ok(None));

    // The scene's RenderSettings object (class 104).
    on(vm, e, "UnityEngine.RenderSettings", &["GetRenderSettings"], 0, true, |e, _, _| {
        let w = e.world()?;
        let id = w.order.iter().copied().find(|i| w.objects.get(i).is_some_and(|o| o.class == 104));
        Ok(Some(w.wrapper_opt(id)))
    });
    // Not rendering for a VR device.
    on(vm, e, "UnityEngine.RenderTexture", &["GetActiveVRUsage"], 0, true, |_, _, _| Ok(Some(Value::I32(0))));
    // Dirty flags and default re-application serve the editor's asset
    // database; a player has nothing to save.
    const SO: &str = "UnityEngine.ScriptableObject";
    on(vm, e, SO, &["SetDirty"], 0, false, |_, _, _| Ok(None));
    on(vm, e, SO, &["INTERNAL_CALL_SetDirty", "ResetAndApplyDefaultInstances"], 1, true, |_, _, _| Ok(None));
    // Layout drivers record what they control (RectTransform editor lock).
    props::table(vm, e, "UnityEngine.RectTransform", &[("drivenByObject", "m_DrivenByObject", P::Object), ("drivenProperties", "m_DrivenProperties", P::Int(0))]);
    // `new Flare()` / 2017.4 `new TextAsset()`.
    on(vm, e, "UnityEngine.Flare", &["Internal_Create"], 1, true, |e, vm, a| {
        super::material::new_asset(e, vm, a[0].as_object()?, 121, "", Fields::default())?;
        Ok(None)
    });
    on(vm, e, "UnityEngine.TextAsset", &["Internal_CreateTextAsset"], 1, true, |e, vm, a| {
        let mut f = Fields::default();
        f.0.push(("m_Script".into(), crate::managed::Value::String(String::new())));
        super::material::new_asset(e, vm, a[0].as_object()?, 49, "", f)?;
        Ok(None)
    });
}
