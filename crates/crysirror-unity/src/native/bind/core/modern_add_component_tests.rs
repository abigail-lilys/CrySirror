// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind::core::create_game_object, lifecycle, session};
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    service::{HostServices, InputFrame},
    state::ClientId,
};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct State(PathBuf);
impl State {
    fn create() -> Result<Self> {
        let p = std::env::temp_dir().canonicalize()?.join(format!(
            "crysirror-add-witness-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        std::fs::create_dir(&p)?;
        Ok(Self(p))
    }
}
impl Drop for State {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn fixture() -> Result<PathBuf> {
    Ok(PathBuf::from(
        std::env::var_os("UNITY_MODERN_ADD_FIXTURE").context("fixture path")?,
    ))
}

#[test]
#[ignore = "authored scene targets and exact original standalone Linux Mono references"]
fn unity_mono_modern_add_component_public_player() -> Result<()> {
    let witness = fixture()?;
    for route in [1, 2] {
        let state = State::create()?;
        let assets = witness.join(route.to_string());
        let project = serde_json::from_value(serde_json::json!({
            "schema":2,"name":"unity-modern-add","content_revision":"1","assets":"game","canvas":[1280,720],
            "clients":[{"name":"game","adapter":"unity","game":"modern-add-witness",
                "config":{"data_dir":"Smoke_Data","backend":"mono","canvas":[1280,720]}}]
        }))?;
        let mut reg = crysirror_runtime::AdapterRegistry::default();
        crate::player::register(&mut reg)?;
        let mut rt =
            crysirror_runtime::runtime::Runtime::with_asset_root(project, &assets, &state.0, reg)?;
        rt.host.window_focused = Some(true);
        let until = Instant::now() + Duration::from_secs(15);
        while rt.poll_vm_preparations()? {
            ensure!(Instant::now() < until, "AddComponent Player boot timeout");
            std::thread::sleep(Duration::from_millis(2));
        }
        for frame in 0..8 {
            rt.tick_control(16, InputFrame::default())
                .with_context(|| format!("profile {witness:?} route {route} frame {frame}"))?;
        }
        let snap = rt.host.log_snapshot(ClientId(1))?;
        let log = snap
            .records
            .iter()
            .map(|r| r.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let actual: Vec<_> = log
            .lines()
            .filter_map(|x| x.strip_prefix("CRYS-MODERN-ADD:"))
            .collect();
        println!("{witness:?} route {route}: {}", actual.join(" -> "));
        ensure!(!log.contains("AddComponent witness mismatch"), "{log}");
        let exactly = |name| -> Result<usize> {
            ensure!(
                actual.iter().filter(|x| **x == name).count() == 1,
                "{name}: {log}"
            );
            Ok(actual.iter().position(|x| *x == name).unwrap())
        };
        let start = exactly("driver-start")?;
        let request = exactly("request")?;
        let awoken = exactly("main-awake")?;
        let enabled = exactly("main-enable")?;
        let main_start = exactly("main-start")?;
        let tick = exactly("first-live-tick")?;
        let updated = exactly("observed-update")?;
        let disable = exactly("main-disable")?;
        let complete = exactly("complete")?;
        let a = exactly("a-awake")?;
        let b = exactly("b-awake")?;
        let a_start = exactly("a-start")?;
        ensure!(
            exactly("mounted")? < start
                && start < request
                && request < awoken
                && awoken < enabled
                && enabled < main_start
                && tick < updated
                && updated < disable
                && disable < complete
                && request < a
                && request < b
                && a < a_start
                && enabled < a_start,
            "{log}"
        );
        if route == 1 {
            let returned = exactly("active-return")?;
            ensure!(
                enabled < returned && a < returned && b < returned && returned < main_start,
                "{log}"
            );
        } else {
            let returned = exactly("inactive-return")?;
            let activated = exactly("activated")?;
            ensure!(
                returned < awoken
                    && returned < a
                    && returned < b
                    && enabled < activated
                    && a < activated
                    && b < activated
                    && activated < main_start,
                "{log}"
            );
        }
        for diagnostic in [
            BAD_TYPE,
            BASE_MONO,
            "not a Unity engine type",
            "not derived from Component",
            "Generic MonoBehaviours are not supported",
            "The script class can't be abstract",
            "'AddConcrete' is already added",
            "Can't add 'AddSibling'",
        ] {
            ensure!(log.contains(diagnostic), "{diagnostic}: {log}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "stock original CIL with private entry and exact metadata"]
fn unity_mono_modern_add_component_original_cil_and_owner() -> Result<()> {
    let witness = fixture()?;
    let version = witness
        .file_name()
        .and_then(|n| n.to_str())
        .context("exact version")?;
    let dir = witness.join("1/Smoke_Data/Managed");
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "UnityEngine.SharedInternalsModule.dll",
        "UnityEngine.ManagedKernelModule.dll",
        "UnityEngine.ScriptingModule.dll",
    ] {
        let f = dir.join(name);
        if f.is_file() {
            vm.load_assembly(&std::fs::read(f)?)?;
        }
    }
    let a = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let app = vm.load_assembly(&std::fs::read(dir.join("Assembly-CSharp.dll"))?)?;
    let e = session::empty_engine_for_target(version, [640, 480], Some(24));
    session::mount_test_assets(&e, &dir, "modern-add")?;
    let manager = e.files()?.player_file("globalgamemanagers")?;
    assert!(installed(&vm, &e).is_none());
    e.bundles()?.resource_file = Some(manager);
    Arc::get_mut(&mut e.files()?.files[manager].file)
        .context("asset owner")?
        .platform = 19;
    assert!(!install(&mut vm, &e));
    Arc::get_mut(&mut e.files()?.files[manager].file)
        .context("asset owner")?
        .platform = 24;
    let entry = installed(&vm, &e)
        .context("original private AddComponent signature and two attribute helpers")?;
    let public = MethodHandle::new(a, entry.p.public);
    let wire = MethodHandle::new(a, entry.p.wire);
    let h = e.world()?.new_scene("Add authority", "Add.unity", 0);
    e.world()?.scene_mut(h).unwrap().loaded = true;
    e.world()?.active_scene = h;
    let id = create_game_object(&e, &mut vm, None, "Add owner", false)?;
    let wrapper = e.world()?.wrapper(id)?;
    let raw = vm.get_field(wrapper.as_object()?, "m_CachedPtr")?;
    let rt = vm.find_type(app, "AddRepeatable")?;
    let v = vm.type_object(&rt)?;
    let _root = vm.root(v)?;
    let v = Value::Object(v);
    let err = vm
        .invoke(public.clone(), &[wrapper.clone(), v.clone()])
        .unwrap_err()
        .to_string();
    ensure!(
        err.contains(NATIVE),
        "exact original leaf was unbound: {err}"
    );
    crate::native::bind::install(&mut vm, &e);
    assert!(vm.has_any_binding(GO, NATIVE, 2, true));
    assert!(!vm.has_named_binding(GO, WRAPPER, 1, false));
    assert!(!vm.has_any_binding(GO, "AddComponent", 1, false));
    assert!(
        vm.invoke(wire.clone(), &[raw.clone(), wrapper.clone()])
            .is_err()
    );
    assert!(
        vm.invoke(wire.clone(), &[Value::NativeInt(isize::MAX), v.clone()])
            .is_err()
    );
    let tr = Value::NativeInt(e.world()?.transform_of(id)? as isize);
    assert!(vm.invoke(wire, &[tr, v.clone()]).is_err());
    e.world()?.scene_mut(h).unwrap().loaded = false;
    let err = vm
        .invoke(public.clone(), &[wrapper.clone(), v.clone()])
        .unwrap_err()
        .to_string();
    ensure!(
        err.contains("not an owned loaded-scene GameObject"),
        "{err}"
    );
    assert_eq!(e.world()?.go(id)?.components.len(), 1);
    e.world()?.scene_mut(h).unwrap().loaded = true;
    for (name, reason) in [
        (
            "AddWithUnknownNativeRequirement",
            "does not construct native UnityEngine.Camera",
        ),
        ("AddCycleA", "cyclic or oversized required-component plan"),
    ] {
        let t = vm.find_type(app, name)?;
        let t = Value::Object(vm.type_object(&t)?);
        let err = vm
            .invoke(public.clone(), &[wrapper.clone(), t])
            .unwrap_err()
            .to_string();
        ensure!(err.contains(reason), "{name}: {err}");
        assert_eq!(e.world()?.go(id)?.components.len(), 1);
    }
    let concrete = vm.find_type(app, "AddConcrete")?;
    let inherited = entry
        .uniqueness(&mut vm, &concrete)?
        .context("decorated root")?;
    assert_eq!(inherited, vm.find_type(app, "AddUniqueBase")?);
    let required = entry.requires(&e, &mut vm, &concrete)?;
    let names = required
        .iter()
        .map(|t| vm.type_name(t))
        .collect::<crysirror_dotnet::clr::Result<Vec<_>>>()?;
    assert_eq!(
        names,
        ["AddDependencyB", "AddDependencyA", "UnityEngine.Transform"]
    );
    let value = vm
        .invoke(public, &[wrapper, v])?
        .context("component return")?;
    assert_eq!(vm.runtime_type(&value)?, rt);
    let child = e.world()?.id(&value)?;
    let handle = e.world()?.marshal_handle(&mut vm, child)?;
    assert!(vm.gc_handle_targets(handle, value.as_object()?));
    assert_eq!(e.world()?.owner(child)?, id);
    lifecycle::destroy_now(&e, &mut vm, child)?;
    assert!(!vm.gc_handle_targets(handle, value.as_object()?));
    assert_eq!(
        vm.get_field(value.as_object()?, "m_CachedPtr")?,
        Value::NativeInt(0)
    );
    println!(
        "{version}: new exact CIL entry, inherited original attributes, invalid raw owner and blocked native/cycle unmutated, owned handle released after teardown"
    );
    Ok(())
}

#[test]
fn unity_mono_modern_add_component_rejects_bare_and_older_profiles() {
    for version in [
        "3.0.0",
        "5.5.6f1",
        "2019.4.9f1",
        "2023.2.22f1",
        "6000.0.85f2",
        "6000.7.0f1",
    ] {
        let mut vm = Runtime::new();
        let e = session::empty_engine(version, [640, 480]);
        assert!(!install(&mut vm, &e));
        assert!(!vm.has_any_binding(GO, NATIVE, 2, true));
    }
}
