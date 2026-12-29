// SPDX-License-Identifier: MPL-2.0
use super::*;
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    service::{HostServices, InputFrame},
    state::ClientId,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn fixture() -> Result<(PathBuf, String)> {
    let p = PathBuf::from(
        std::env::var_os("UNITY_MONO_RESOURCES_FIXTURE")
            .context("exact Mono Resources lifecycle fixture")?,
    );
    let version = p
        .file_name()
        .and_then(|v| v.to_str())
        .context("expected an exact release fixture directory")?
        .to_owned();
    ensure!(matches!(
        version.as_str(),
        "2023.2.22f1" | "6000.0.85f2" | "6000.7.0f1"
    ));
    Ok((p, version))
}

struct StateDir(PathBuf);
impl StateDir {
    fn new() -> Result<Self> {
        let dir = std::env::temp_dir().canonicalize()?.join(format!(
            "crys-owned-resource-fixture-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        std::fs::create_dir(&dir)?;
        Ok(Self(dir))
    }
}
impl Drop for StateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn verify(log: &str) -> Result<()> {
    let markers = log
        .lines()
        .filter_map(|l| l.strip_prefix("CRYS-RESOURCE-LIFECYCLE:"))
        .collect::<Vec<_>>();
    assert_eq!(
        markers,
        [
            "a.awake-load-real-bytes",
            "a.enable",
            "a.start",
            "b.additive-queued",
            "b.awake-reuses-asset",
            "b.enable",
            "b.additive-completed",
            "b.start",
            "b.active",
            "a.unload-queued",
            "a.disable",
            "a.destroy",
            "a.unload-completed",
            "b.retains-a-released-owner",
            "shared-unloaded-and-rehydrated",
            "child.destroy-queued",
            "child.destroyed",
            "child.released-asset-survives",
            "quit.requested",
            "quit.wants",
            "b.application-quit",
            "quit.commit",
            "b.disable",
            "b.destroy",
        ],
        "{log}"
    );
    ensure!(!log.contains("Resource mismatch:"), "{log}");
    println!("{} markers: {}", markers.len(), markers.join(" -> "));
    Ok(())
}

#[test]
#[ignore = "requires exact Linux x64 Mono modules and authored ResourceManager and scenes"]
fn unity_mono_resources_lifecycle_public_player() -> Result<()> {
    let (root, version) = fixture()?;
    let state = StateDir::new()?;
    let project = serde_json::from_value(serde_json::json!({
        "schema":2,"name":"unity-resource-lifecycle","content_revision":"1","assets":"game","canvas":[640,480],
        "clients":[{"name":"game","adapter":"unity","game":"resource-lifecycle-fixture",
                    "config":{"data_dir":"Smoke_Data","backend":"mono","canvas":[640,480]}}],
    }))?;
    let mut registry = crysirror_runtime::AdapterRegistry::default();
    crate::player::register(&mut registry)?;
    let mut rt = crysirror_runtime::runtime::Runtime::with_asset_root(
        project,
        &root.join("1"),
        &state.0,
        registry,
    )?;
    rt.host.window_focused = Some(true);
    let deadline = Instant::now() + Duration::from_secs(15);
    while rt.poll_vm_preparations()? {
        ensure!(
            Instant::now() < deadline,
            "fixture player readiness timeout"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    for f in 1..=14 {
        rt.tick_control(16, InputFrame::default())
            .with_context(|| format!("{version} resource lifecycle frame {f}"))?;
    }
    let diag = rt.inspect();
    let log = rt
        .host
        .log_snapshot(ClientId(1))?
        .records
        .into_iter()
        .map(|r| r.message)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(rt.vm_sessions_halted(), "{diag}\n{log}");
    assert_eq!(diag["sessions"][0]["native"]["requested_exit_code"], 41);
    verify(&log)?;
    println!(
        "{version}: real public Halted frame {:?} exit 41",
        diag["sessions"][0]["native"]["frame"]
    );
    Ok(())
}

#[test]
#[ignore = "requires exact Linux x64 Mono modules and authored ResourceManager and scenes"]
fn unity_mono_resources_lifecycle_associations_retire_and_reload() -> Result<()> {
    use crate::native::session::{Session, Setup};
    let (root, version) = fixture()?;
    let state = StateDir::new()?;
    let assets = root.join("1");
    let dir = assets.join("Smoke_Data/Managed");
    let mut vm = Runtime::with_game_config(Default::default());
    let mut core = None;
    for n in [
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
        "Assembly-CSharp",
    ] {
        let p = dir.join(format!("{n}.dll"));
        if p.is_file() {
            let a = vm.load_assembly(&std::fs::read(p)?)?;
            if n == "UnityEngine.CoreModule" {
                core = Some(a);
            }
        }
    }
    let core = core.context("exact CoreModule")?;
    let empty = crate::native::session::empty_engine_for_target(&version, [640, 480], Some(24));
    install(&mut vm, &empty);
    assert!(!vm.has_any_binding(RES, "Load_Injected", 2, true));
    assert!(!vm.has_any_binding(RES, "UnloadAsset_Injected", 1, true));
    assert!(!vm.has_any_binding(TEXT, "get_bytes_Injected", 1, true));

    let mut fs = crysirror_runtime::vfs::DiskVfs::new(&assets, &state.0)?;
    fs.register(ClientId(1), "unity", "resource-lifecycle-fixture")?;
    let storage = fs.storage(ClientId(1))?;
    let mut log = Vec::new();
    let registry =
        crate::native::trees::build(storage.as_ref(), "Smoke_Data", &|| Ok(()), &mut log)?;
    let mut s = Session::start(
        &mut vm,
        Setup {
            host_font: None,
            script_aliases: Default::default(),
            catalog: Default::default(),
            storage,
            registry,
            data_dir: "Smoke_Data".into(),
            build_scenes: vec![
                "Assets/TestOnly/ResourceA.unity".into(),
                "Assets/TestOnly/ResourceB.unity".into(),
            ],
            unity_version: version.clone(),
            identity: crate::player_settings::ApplicationInfo {
                product: "Resource Lifecycle".into(),
                company: "Fixture".into(),
                version: None,
                cloud_project: None,
                build_guid: None,
                pro_build: None,
            },
            canvas: [640, 480],
            log,
        },
        &[],
        0,
    )?;
    let engine = s.engine.clone();
    let asset = |path| -> R<(Source, i32)> {
        let owners = engine.bundles()?;
        owners
            .resource_text_owners
            .iter()
            .find_map(|(&src, &id)| (src.path_id == path).then_some((src, id)))
            .ok_or_else(|| host("expected one tracked ResourceManager owner"))
    };
    let (src, first) = asset(1101)?;
    let cleanup = vm.find_method(core, RES, "UnloadAsset_Injected", 1)?;
    let read = vm.find_method(core, TEXT, "get_bytes_Injected", 1)?;
    // Rejected foreign pointers and native null are distinct.
    vm.invoke(cleanup.clone(), &[Value::NativeInt(0)])?;
    let frame_a = {
        let w = s.engine.world()?;
        w.scene(w.active_scene)
            .context("real first scene")?
            .roots
            .clone()
    };
    assert_eq!(frame_a.len(), 1);
    for n in [frame_a[0] as isize, 1isize << 45] {
        let ptr = Value::NativeInt(n);
        assert!(vm.invoke(cleanup.clone(), &[ptr.clone()]).is_err());
        assert!(vm.invoke(read.clone(), &[ptr]).is_err());
    }
    let raw = s.engine.world()?.wrapper(first)?.as_object()?;
    let guard = vm.root(raw)?;
    let original_handle = s.engine.world()?.marshal_handle(&mut vm, first)?;
    assert!(vm.gc_handle_targets(original_handle, raw));
    assert_eq!(s.engine.loaded.lock().unwrap().get(&src), Some(&first));
    let mut last = None;
    let mut observed_replacement = false;
    let mut log = vm.take_output();
    let mut exit = None;
    for f in 1..=14 {
        s.update(&mut vm, f * 16)
            .with_context(|| format!("actual Session resource frame {f}"))?;
        log.push_str(&vm.take_output());
        let (_, id) = asset(1101)?;
        if id != first && !observed_replacement {
            observed_replacement = true;
            assert!(
                frame_a
                    .iter()
                    .all(|r| !s.engine.world().unwrap().objects.contains_key(r))
            );
            assert!(!vm.gc_handle_targets(original_handle, raw));
            assert_eq!(
                vm.get_field(guard.object(), "m_CachedPtr")?
                    .as_native_int()?,
                0
            );
            assert!(
                vm.invoke(read.clone(), &[Value::NativeInt(first as isize)])
                    .is_err()
            );
            assert!(
                vm.invoke(cleanup.clone(), &[Value::NativeInt(first as isize)])
                    .is_err()
            );
            assert_eq!(s.engine.loaded.lock().unwrap().get(&src), Some(&id));
            let (_, other) = asset(1102)?;
            let one = s.engine.world()?.wrapper(id)?.as_object()?;
            let two = s.engine.world()?.wrapper(other)?.as_object()?;
            let h1 = s.engine.world()?.marshal_handle(&mut vm, id)?;
            let h2 = s.engine.world()?.marshal_handle(&mut vm, other)?;
            assert_ne!(raw, one);
            assert_ne!(h1, h2);
            last = Some((one, two, h1, h2, id, other));
        }
        if s.quit_pending()? {
            exit = s.finish_quit(&mut vm)?;
            log.push_str(&vm.take_output());
            break;
        }
    }
    assert!(observed_replacement);
    assert_eq!(exit, Some(41), "{log}");
    assert!(!s.quit_pending()?);
    let (one, two, h1, h2, id, other) = last.context("two genuine pending world assets")?;
    assert!(!vm.gc_handle_targets(h1, one));
    assert!(!vm.gc_handle_targets(h2, two));
    let w = s.engine.world()?;
    assert!(
        w.scenes.is_empty()
            && w.active_scene == 0
            && !w.objects.contains_key(&id)
            && !w.objects.contains_key(&other)
    );
    drop(w);
    assert!(s.engine.bundles()?.resource_text_owners.is_empty());
    assert!(
        s.engine
            .loaded
            .lock()
            .unwrap()
            .keys()
            .all(|s| ![1101, 1102].contains(&s.path_id))
    );
    verify(&log)?;
    println!(
        "{version}: one original association retired; two distinct remaining assets and their handles released after quit callbacks"
    );
    Ok(())
}
