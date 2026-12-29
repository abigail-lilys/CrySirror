// SPDX-License-Identifier: MPL-2.0
use super::super::{Session, Setup, quit::Profile};
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    service::{HostServices, InputFrame},
    state::ClientId,
};
use crysirror_dotnet::clr::Runtime;
use std::{
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct StateDir(PathBuf);
impl StateDir {
    fn new() -> Result<Self> {
        let base = std::env::temp_dir().canonicalize()?.join(format!(
            "crys-original-linux-quit-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
        ));
        std::fs::create_dir(&base)?;
        Ok(Self(base))
    }
}
impl Drop for StateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> Result<(PathBuf, String)> {
    let p = PathBuf::from(
        std::env::var_os("UNITY_MONO_EARLY_QUIT_FIXTURE")
            .context("exact Linux Mono quiet-quit serialized fixture")?,
    );
    let version = p
        .file_name()
        .and_then(|v| v.to_str())
        .context("Unity profile label")?
        .to_owned();
    ensure!(matches!(
        version.as_str(),
        "2023.2.22f1" | "6000.0.85f2" | "6000.7.0f1"
    ));
    Ok((p, version))
}

fn verify_markers(version: &str, log: &str) -> Result<()> {
    let actual = log
        .lines()
        .filter_map(|l| l.strip_prefix("CRYS-EARLY-LINUX-QUIT:"))
        .collect::<Vec<_>>();
    let mut expected = vec!["awake", "enable", "start", "request.11-13", "wants.veto"];
    if version != "6000.7.0f1" {
        expected.push("broadcast.rejected");
    }
    expected.extend([
        "resume.after-veto",
        "request.17",
        "wants.cancel",
        "broadcast.cancel",
        "cancel",
        "resume.after-cancel",
        "request.23-29",
        "wants.accept",
        "broadcast.accept",
        "request.reentrant.99",
        "commit",
        "disable",
        "destroy",
    ]);
    assert_eq!(actual, expected, "{log}");
    ensure!(!log.contains("Quit mismatch:"), "{log}");
    println!(
        "{version}, {} Unity lifecycle markers: {}",
        actual.len(),
        actual.join(" -> ")
    );
    Ok(())
}

#[test]
#[ignore = "requires exact original Linux x64 Mono support modules and authored quit fixture"]
fn unity_mono_early_linux_quit_public_halts_exact_once() -> Result<()> {
    let (root, version) = fixture()?;
    let state = StateDir::new()?;
    let project = serde_json::from_value(serde_json::json!({
        "schema":2, "name":"unity-early-linux-quit","content_revision":"1",
        "assets":"game","canvas":[640,480],
        "clients":[{"name":"game","adapter":"unity","game":"authorized-linux-quit-fixture",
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
            "quit Player preparation timeout in {version}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    for i in 1..=8 {
        rt.tick_control(16, InputFrame::default())
            .with_context(|| format!("{version} lifecycle frame {i}"))?;
        assert_eq!(
            rt.vm_sessions_halted(),
            i >= 3,
            "frame {i}: {}",
            rt.inspect()["sessions"]
        );
    }
    let diag = rt.inspect();
    let s = &diag["sessions"][0];
    assert_eq!(s["yield"], "Halted");
    assert_eq!(s["native"]["frame"], 3);
    assert_eq!(s["native"]["requested_exit_code"], 29);
    let log = rt
        .host
        .log_snapshot(ClientId(1))?
        .records
        .into_iter()
        .map(|r| r.message)
        .collect::<Vec<_>>()
        .join("\n");
    verify_markers(&version, &log)?;
    println!("{version}: public VmYield::Halted(frame=3, requested_exit_code=29)");
    Ok(())
}

#[test]
#[ignore = "requires exact original Linux x64 Mono support modules and authored quit fixture"]
fn unity_mono_early_linux_quit_clears_real_scene_roots() -> Result<()> {
    let (root, version) = fixture()?;
    let state = StateDir::new()?;
    let asset_root = root.join("1");
    let state_dir = "Smoke_Data";
    let dir = asset_root.join(state_dir).join("Managed");
    let mut vm = Runtime::with_game_config(Default::default());
    if version != "6000.7.0f1" {
        assert!(Profile::for_player(&vm, &version, 24).is_none());
    }
    for name in [
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
        "UnityEngine.AnimationModule",
        "Assembly-CSharp",
    ] {
        let p = dir.join(format!("{name}.dll"));
        if p.is_file() {
            vm.load_assembly(&std::fs::read(p)?)?;
        }
    }
    if version != "6000.7.0f1" {
        assert!(matches!(
            Profile::for_player(&vm, &version, 24),
            Some(Profile::LinuxBroadcastOnVeto)
        ));
        assert!(Profile::for_player(&vm, &version, 19).is_none());
        let other = if version == "2023.2.22f1" {
            "6000.0.85f2"
        } else {
            "2023.2.22f1"
        };
        assert!(Profile::for_player(&vm, other, 24).is_none());
        assert!(Profile::for_player(&vm, "6000.1.17f1", 24).is_none());
    }
    let mut fs = crysirror_runtime::vfs::DiskVfs::new(&asset_root, &state.0)?;
    fs.register(ClientId(1), "unity", "authorized-linux-quit-fixture")?;
    let storage = fs.storage(ClientId(1))?;
    let mut log = Vec::new();
    let registry = crate::native::trees::build(storage.as_ref(), state_dir, &|| Ok(()), &mut log)?;
    let setup = Setup {
        host_font: None,
        script_aliases: Default::default(),
        catalog: Default::default(),
        storage,
        registry,
        data_dir: state_dir.into(),
        build_scenes: vec!["Assets/TestOnly/TagQuery.unity".into()],
        unity_version: version.clone(),
        identity: crate::player_settings::ApplicationInfo {
            product: "CrySirror Linux Quit verification".into(),
            company: "Fixture".into(),
            version: None,
            cloud_project: None,
            build_guid: None,
            pro_build: None,
        },
        canvas: [640, 480],
        log,
    };
    let mut s = Session::start(&mut vm, setup, &[], 0)?;
    let roots = {
        let w = s.engine.world()?;
        let r = w
            .scene(w.active_scene)
            .context("original imported scene mounted")?
            .roots
            .clone();
        ensure!(r.len() >= 2, "fixture has real scene roots");
        r
    };
    for i in 1..=3 {
        s.update(&mut vm, i * 16)?;
        assert!(s.quit_pending()?);
        if i < 3 {
            assert_eq!(s.finish_quit(&mut vm)?, None);
            let w = s.engine.world()?;
            assert_eq!(w.scene(w.active_scene).unwrap().roots, roots);
            assert!(roots.iter().all(|r| w.objects.contains_key(r)));
            drop(w);
            assert!(!s.quit_pending()?);
            assert_eq!(s.engine.settings()?.quit_exit_code, 0);
        } else {
            assert_eq!(s.finish_quit(&mut vm)?, Some(29));
        }
    }
    assert!(!s.quit_pending()?);
    assert_eq!(s.finish_quit(&mut vm)?, None);
    {
        let w = s.engine.world()?;
        assert!(w.scenes.is_empty());
        assert!(w.persistent_roots.is_empty());
        assert_eq!(w.active_scene, 0);
        assert!(roots.iter().all(|r| !w.objects.contains_key(r)));
    }
    assert!(crate::native::lifecycle::all_scripts(&s.engine)?.is_empty());
    let text = vm.take_output();
    verify_markers(&version, &text)?;
    println!(
        "{version}: two canceled frames kept {} original roots; accepted exit destroyed them, cleared active scene, and cannot dispatch a second quit",
        roots.len()
    );
    Ok(())
}
