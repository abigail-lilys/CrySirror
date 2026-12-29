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
        std::env::var_os("UNITY_MONO_RESOURCE_ASYNC_FIXTURE")
            .context("exact Mono asynchronous Resources fixture")?,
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
        .filter_map(|l| l.strip_prefix("CRYS-RESOURCE-ASYNC:"))
        .collect::<Vec<_>>();
    assert_eq!(
        markers,
        [
            "a.queued-three",
            "a.shared-completed",
            "a.absent-completed",
            "a.wrong-type-completed",
            "a.start",
            "a.before-late",
            "a.late-completed-inline",
            "a.after-late",
            "b.additive-queued",
            "b.awake-eager-owned-still-pending",
            "b.start",
            "b.eager-completed-later",
            "a.unload-queued",
            "a.destroy",
            "a.unload-completed",
            "b.pending-then-quit",
            "b.application-quit",
            "b.destroy",
        ],
        "{log}"
    );
    ensure!(!log.contains("RESOURCE-ASYNC-MISMATCH:"), "{log}");
    println!("{} markers: {}", markers.len(), markers.join(" -> "));
    Ok(())
}
#[test]
#[ignore = "requires exact Linux x64 Mono modules and authored ResourceManager and scenes"]
fn unity_mono_resource_async_public_crosses_scene_and_quits() -> Result<()> {
    let (root, version) = fixture()?;
    let state = StateDir::new()?;
    let project = serde_json::from_value(serde_json::json!({
        "schema":2,"name":"unity-resource-async","content_revision":"1","assets":"game","canvas":[640,480],
        "clients":[{"name":"game","adapter":"unity","game":"resource-async-fixture",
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
            .with_context(|| format!("{version} resource async frame {f}"))?;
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
    assert_eq!(diag["sessions"][0]["native"]["requested_exit_code"], 43);
    verify(&log)?;
    println!(
        "{version}: real public Halted frame {:?} exit 43",
        diag["sessions"][0]["native"]["frame"]
    );
    Ok(())
}

#[test]
#[ignore = "requires exact original Linux x64 Mono and three serialized TextAssets"]
fn unity_mono_resource_async_preload_owner_publish_and_retire() -> Result<()> {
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
    super::super::resources_mono::install(&mut vm, &empty);
    assert!(!vm.has_any_binding(RES, IMPORT, 2, true));

    let mut fs = crysirror_runtime::vfs::DiskVfs::new(&assets, &state.0)?;
    fs.register(ClientId(1), "unity", "resource-async-fixture")?;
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

    let e = s.engine.clone();
    let tracked = |id: i64| -> R<bool> {
        Ok(e.loaded
            .lock()
            .map_err(|_| host("test load identities"))?
            .keys()
            .any(|s| s.path_id == id))
    };
    assert!(
        !tracked(1101)? && !tracked(1102)? && !tracked(1103)?,
        "request enqueue is not a synchronous asset read"
    );
    let initial = {
        let t = e.ops.lock().unwrap();
        let result =
            t.0.iter()
                .filter(|(_, o)| o.resource_async.is_some())
                .map(|(id, op)| {
                    assert!(!op.native_pending && !op.done && op.deferred && op.result.is_none());
                    assert_eq!(op.owner_heap, vm.heap.id());
                    let owner = op.native_owner.unwrap();
                    assert_eq!(vm.get_field(owner, "m_Ptr").unwrap(), Value::NativeInt(*id));
                    (*id, owner)
                })
                .collect::<Vec<_>>();
        assert_eq!(result.len(), 3);
        result
    };
    let ty = vm.find_type(core, OP)?;
    let stranger = Value::Object(vm.new_object(&ty)?);
    let claim = vm.find_method(core, OP, "InternalSetManagedObject", 2)?;
    assert!(
        vm.invoke(claim, &[Value::NativeInt(initial[0].0), stranger])
            .is_err()
    );
    let mut log = vm.take_output();
    let mut exit = None;
    for f in 1..=13 {
        s.update(&mut vm, f * 16)
            .with_context(|| format!("{version} actual async Session frame {f}"))?;
        log.push_str(&vm.take_output());
        if f == 1 {
            assert!(tracked(1101)? && !tracked(1102)? && !tracked(1103)?);
            let t = e.ops.lock().unwrap();
            assert!(initial.iter().all(|(id, _)| {
                t.0.get(id)
                    .is_some_and(|o| o.done && o.result.is_none() && o.wrapper.is_none())
            }));
        }
        if s.quit_pending()? {
            let (pending, raw) = {
                let t = e.ops.lock().unwrap();
                let mut pending =
                    t.0.iter()
                        .filter(|(_, o)| o.resource_async.is_some() && !o.done);
                let (&id, o) = pending.next().context("real uncompleted request at quit")?;
                assert_eq!(
                    o.resource_async
                        .as_ref()
                        .and_then(|r| r.source)
                        .map(|s| s.path_id),
                    Some(1103)
                );
                assert!(pending.next().is_none());
                (
                    id,
                    o.native_owner.context("claimed original ResourceRequest")?,
                )
            };
            assert_eq!(vm.get_field(raw, "m_Ptr")?.as_native_int()?, pending);
            assert!(
                !tracked(1103)?,
                "quit must not start or publish queued resource"
            );
            exit = s.finish_quit(&mut vm)?;
            log.push_str(&vm.take_output());
            assert_eq!(vm.get_field(raw, "m_Ptr")?.as_native_int()?, 0);
            assert!(
                e.ops
                    .lock()
                    .unwrap()
                    .0
                    .values()
                    .all(|o| o.resource_async.is_none())
            );
            assert!(!tracked(1101)? && !tracked(1102)? && !tracked(1103)?);
            break;
        }
    }
    assert_eq!(exit, Some(43), "{log}");
    assert!(e.bundles()?.resource_text_owners.is_empty());
    verify(&log)?;
    println!(
        "{version}: serialized publication, pending wrapper auth, no extra result root, actual quit retires all scoped requests"
    );
    Ok(())
}

#[test]
#[ignore = "requires exact authored forced/unforced SceneManager and resource fixtures"]
fn unity_mono_resource_request_forced_scene_barrier_retires_and_reloads() -> Result<()> {
    let root = PathBuf::from(
        std::env::var_os("UNITY_MONO_RESOURCE_BARRIER_FIXTURE")
            .context("exact ResourceRequest barrier fixture")?,
    );
    let version = root
        .file_name()
        .and_then(|p| p.to_str())
        .context("Unity version")?;
    ensure!(matches!(
        version,
        "2023.2.22f1" | "6000.0.85f2" | "6000.7.0f1"
    ));
    let forced = match root
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|p| p.to_str())
    {
        Some("forced") => true,
        Some("unforced") => false,
        _ => anyhow::bail!("expected forced/unforced fixture parent"),
    };
    let state = StateDir::new()?;
    let project = serde_json::from_value(serde_json::json!({
        "schema":2,"name":"unity-resource-scene-order","content_revision":"1","assets":"game","canvas":[640,480],
        "clients":[{"name":"game","adapter":"unity","game":"resource-barrier-fixture",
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
    let start = Instant::now();
    while rt.poll_vm_preparations()? {
        ensure!(
            start.elapsed() < Duration::from_secs(15),
            "fixture player preparation time"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    for f in 1..=14 {
        rt.tick_control(16, InputFrame::default())
            .with_context(|| format!("{version} resource barrier actor frame {f}"))?;
    }
    let log = rt
        .host
        .log_snapshot(ClientId(1))?
        .records
        .into_iter()
        .map(|r| r.message)
        .collect::<Vec<_>>()
        .join("\n");
    let diag = rt.inspect();
    ensure!(
        rt.vm_sessions_halted(),
        "actual public VM did not halt: {diag}\n{log}"
    );
    ensure!(
        diag["sessions"][0]["native"]["requested_exit_code"] == 43,
        "{diag}\n{log}"
    );
    ensure!(!log.contains("RESOURCE-BARRIER-MISMATCH:"), "{log}");
    let common_first = ["a.earlier-queued", "a.scene-submitted", "a.later-queued"];
    let forced_middle = [
        "a.earlier-complete-and-retired",
        "a.reentrant-queued",
        "b.awake",
    ];
    let unforced_middle = [
        "b.awake",
        "a.earlier-complete-and-retired",
        "a.reentrant-queued",
    ];
    let common_last = [
        "b.reopened-retired-resource",
        "b.later-completed",
        "b.start",
        "b.reentrant-completed",
        "b.queued-a-unload",
        "a.destroy",
        "b.a-removed",
        "b.quit-request",
        "b.application-quit",
        "b.destroy",
    ];
    let predicted = common_first
        .into_iter()
        .chain(if forced {
            forced_middle
        } else {
            unforced_middle
        })
        .chain(common_last)
        .collect::<Vec<_>>();
    let actual = log
        .lines()
        .filter_map(|s| s.strip_prefix("CRYS-RESOURCE-BARRIER:"))
        .collect::<Vec<_>>();
    assert_eq!(actual, predicted, "{log}");
    println!(
        "{version} forced={forced} {} ordered markers; Halted {:?} exit43",
        actual.len(),
        diag["sessions"][0]["native"]["frame"]
    );
    println!("{}", actual.join(" -> "));
    Ok(())
}
