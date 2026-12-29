// SPDX-License-Identifier: MPL-2.0
//! Deferred standalone Mono quit. Windows sends the object message before
//! testing the managed veto. The Linux 6000.7.0f1 scripting path vetoes first.
use crate::native::{
    Engine, R, host, lifecycle,
    world::{Kind, PERSISTENT_SCENE},
};
use crysirror_dotnet::clr::{Runtime, Value};

#[derive(Clone, Copy)]
pub(super) enum Profile {
    Legacy,
    Events,
    Linux6000_7,
    LinuxBroadcastOnVeto,
}

impl Profile {
    pub(super) fn for_player(vm: &Runtime, version: &str, build_target: i32) -> Option<Self> {
        match (build_target, version) {
            (19, "5.5.6f1" | "2017.4.24f1") => Some(Self::Legacy),
            (19, "2017.1.5f1" | "2017.2.5f1" | "2017.3.1f1")
                if crate::player_objects::win64_mono_scene17(vm, version, build_target).is_some() =>
            {
                Some(Self::Legacy)
            }
            (19, "5.6.2f1" | "5.6.7f1")
                if crate::player_objects::original_windows_mono56(vm, version) =>
            {
                Some(Self::Legacy)
            }
            (19, "2018.2.21f1" | "2019.4.9f1") => Some(Self::Events),
            (24, "6000.7.0f1") => Some(Self::Linux6000_7),
            (24, _) if super::quit_early_linux::verified(vm, version) => {
                Some(Self::LinuxBroadcastOnVeto)
            }
            _ => None,
        }
    }
}

fn call_event(e: &Engine, vm: &mut Runtime, name: &str) -> R<Option<Value>> {
    let application = e.managed_type(vm, "UnityEngine.Application")?;
    let callback = vm.find_method(application.assembly, "UnityEngine.Application", name, 0)?;
    lifecycle::guarded(e, vm, name, |vm| vm.invoke(callback, &[]))
}

fn can_quit(e: &Engine, vm: &mut Runtime) -> R<bool> {
    match call_event(e, vm, "Internal_ApplicationWantsToQuit")? {
        Some(Value::I32(0)) | None => Ok(false),
        Some(Value::I32(_)) => Ok(true),
        Some(_) => Err(host("Application quit veto did not return Boolean")),
    }
}

pub(super) fn finish(e: &Engine, vm: &mut Runtime, profile: Profile) -> R<Option<i32>> {
    let code = {
        let settings = e.settings()?;
        if !settings.quit_requested {
            return Ok(None);
        }
        settings.quit_exit_code
    };
    let broadcasts_on_veto = matches!(profile, Profile::LinuxBroadcastOnVeto);
    if broadcasts_on_veto {
        // The earlier Linux player latches the code before dispatching callbacks.
        e.settings()?.quit_exit_code = 0;
    }
    if (broadcasts_on_veto || matches!(profile, Profile::Linux6000_7)) && !can_quit(e, vm)? {
        let mut settings = e.settings()?;
        settings.quit_requested = false;
        settings.quit_exit_code = 0;
        if !broadcasts_on_veto {
            return Ok(None);
        }
    }
    for id in lifecycle::all_scripts(e)? {
        let live_active = {
            let w = e.world()?;
            match w.objects.get(&id).map(|o| &o.kind) {
                Some(Kind::Script(script)) => script.go.is_some_and(|go| {
                    w.go(go).is_ok_and(|object| {
                        (object.scene == PERSISTENT_SCENE
                            || w.scene(object.scene).is_some_and(|s| s.loaded))
                            && w.active_in_hierarchy(go)
                    })
                }),
                _ => false,
            }
        };
        if live_active {
            // Disabled behaviours on active GameObjects still receive it.
            lifecycle::send(e, vm, id, "OnApplicationQuit")?;
        }
    }

    if matches!(profile, Profile::Events) && !can_quit(e, vm)? {
        e.settings()?.quit_requested = false;
    }
    if !std::mem::take(&mut e.settings()?.quit_requested) {
        // A veto is not a shutdown; subsequent requests are new attempts.
        return Ok(None);
    }
    if !matches!(profile, Profile::Legacy) {
        call_event(e, vm, "Internal_ApplicationQuit")?;
    }
    let roots = {
        let w = e.world()?;
        w.scenes
            .iter()
            .filter(|s| s.loaded)
            .flat_map(|s| s.roots.iter())
            .chain(w.persistent_roots.iter())
            .copied()
            .collect::<Vec<_>>()
    };
    for root in roots {
        lifecycle::destroy_now(e, vm, root)?;
    }
    crate::native::bind::uir::flush_on_quit(e, vm)?;
    crate::native::bind::assets::release_resources_for_quit(e, vm)?;
    let mut w = e.world()?;
    w.scenes.clear();
    w.active_scene = 0;
    drop(w);
    if broadcasts_on_veto {
        let mut settings = e.settings()?;
        settings.quit_requested = false;
        settings.quit_exit_code = 0;
    }
    Ok(Some(code))
}

#[test]
#[ignore = "set UNITY_ORIGINAL_WIN56_MANAGED and UNITY_ORIGINAL_WIN56_VERSION to one original Win64 Player"]
fn original_windows_mono56_quit_profile_is_exact() -> anyhow::Result<()> {
    use std::{env, fs, path::PathBuf};

    let root = PathBuf::from(env::var("UNITY_ORIGINAL_WIN56_MANAGED")?);
    let version = env::var("UNITY_ORIGINAL_WIN56_VERSION")?;
    let other = match version.as_str() {
        "5.6.2f1" => "5.6.7f1",
        "5.6.7f1" => "5.6.2f1",
        _ => anyhow::bail!("expected an original 5.6 Win64 release, got {version}"),
    };

    let mut vm = Runtime::with_game_config(Default::default());
    assert!(Profile::for_player(&vm, &version, 19).is_none());
    vm.load_assembly(&fs::read(root.join("mscorlib.dll"))?)?;
    let unity = vm.load_assembly(&fs::read(root.join("UnityEngine.dll"))?)?;
    for name in ["Quit", "CancelQuit"] {
        assert!(
            vm.find_method(unity, "UnityEngine.Application", name, 0)
                .is_ok()
        );
    }
    assert!(matches!(
        Profile::for_player(&vm, &version, 19),
        Some(Profile::Legacy)
    ));
    assert!(Profile::for_player(&vm, other, 19).is_none());
    assert!(Profile::for_player(&vm, "5.6.3f1", 19).is_none());
    for wrong_target in [-1, 2, 5, 24] {
        assert!(Profile::for_player(&vm, &version, wrong_target).is_none());
    }
    eprintln!(
        "5.6 Win64 quit: exact official {version} module and target; foreign module/version/target refused"
    );
    Ok(())
}
