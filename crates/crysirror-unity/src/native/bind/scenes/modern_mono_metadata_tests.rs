// SPDX-License-Identifier: MPL-2.0
use super::*;
use anyhow::{Context, Result, ensure};
use crysirror_core::{
    service::{HostServices, InputFrame},
    state::ClientId,
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn fixture() -> Result<(PathBuf, String)> {
    let root = PathBuf::from(
        std::env::var_os("UNITY_MONO_SCENE_METADATA_FIXTURE")
            .context("exact modern scene metadata fixture")?,
    );
    let version = root
        .file_name()
        .and_then(|x| x.to_str())
        .context("exact Unity version")?
        .to_owned();
    ensure!(matches!(
        version.as_str(),
        "2023.2.22f1" | "6000.0.85f2" | "6000.7.0f1"
    ));
    Ok((root.join("1"), version))
}

struct StateDir(PathBuf);
impl StateDir {
    fn new() -> Result<Self> {
        let p = std::env::temp_dir().canonicalize()?.join(format!(
            "crys-local-scene-metadata-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        ));
        std::fs::create_dir(&p)?;
        Ok(Self(p))
    }
}
impl Drop for StateDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "requires exact original Linux Mono framework and authored scene/managed package"]
fn unity_mono_scene_metadata_public_create_rename_switch_unload_and_quit() -> Result<()> {
    let (root, version) = fixture()?;
    let state = StateDir::new()?;
    let project = serde_json::from_value(serde_json::json!({
        "schema":2,"name":"unity-scene-metadata-lifecycle","content_revision":"1","assets":"game","canvas":[640,480],
        "clients":[{"name":"game","adapter":"unity","game":"scene-metadata-fixture",
                    "config":{"data_dir":"Smoke_Data","backend":"mono","canvas":[640,480]}}],
    }))?;
    let mut registry = crysirror_runtime::AdapterRegistry::default();
    crate::player::register(&mut registry)?;
    let mut rt =
        crysirror_runtime::runtime::Runtime::with_asset_root(project, &root, &state.0, registry)?;
    rt.host.window_focused = Some(true);
    let deadline = Instant::now() + Duration::from_secs(15);
    while rt.poll_vm_preparations()? {
        ensure!(
            Instant::now() < deadline,
            "fixture player readiness timeout"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    for f in 1..=13 {
        rt.tick_control(16, InputFrame::default())
            .with_context(|| format!("{version} real scene metadata frame {f}"))?;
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
    assert_eq!(diag["sessions"][0]["native"]["requested_exit_code"], 47);
    assert!(!log.contains("SCENE-METADATA-MISMATCH:"), "{log}");
    let actual = log
        .lines()
        .filter_map(|s| s.strip_prefix("CRYS-SCENE-METADATA:"))
        .collect::<Vec<_>>();
    assert_eq!(
        actual,
        [
            "a.saved-and-invalid",
            "a.saved-rename-refused",
            "memory.created",
            "memory.renamed-and-duplicate-refused",
            "memory.unload-queued",
            "memory.unload-completed",
            "b.additive-queued",
            "b.awake",
            "b.start",
            "b.real-active",
            "a.unload-queued",
            "a.disable",
            "a.destroy",
            "a.unload-completed",
            "b.retains-own-metadata",
            "b.application-quit",
            "b.disable",
            "b.destroy",
        ],
        "{log}"
    );
    println!(
        "{version}: {} exact public markers, real Halted {:?}, exit47",
        actual.len(),
        diag["sessions"][0]["native"]["frame"]
    );
    Ok(())
}

type TestWorld = (Runtime, crate::native::session::Session, usize, usize);
fn world(root: &Path, version: &str, state: &StateDir) -> Result<TestWorld> {
    use crate::native::session::{Session, Setup};
    let mut vm = Runtime::with_game_config(Default::default());
    let mut core = None;
    let mut probe = None;
    for n in [
        "Unity.Scripting",
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.ManagedKernelModule",
        "UnityEngine.ScriptingModule",
        "UnityEngine.CoreModule",
        "Assembly-CSharp",
    ] {
        let p = root.join(format!("Smoke_Data/Managed/{n}.dll"));
        if p.is_file() {
            let a = vm.load_assembly(&std::fs::read(p)?)?;
            if n == "UnityEngine.CoreModule" {
                core = Some(a);
            }
            if n == "Assembly-CSharp" {
                probe = Some(a);
            }
        }
    }
    let core = core.context("exact original CoreModule")?;
    let probe = probe.context("exact guest probe")?;
    let e = crate::native::session::empty_engine_for_target(version, [640, 480], Some(24));
    assert!(
        detect(&mut vm, &e).is_none(),
        "unmounted exact module is not sufficient"
    );
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(root, &state.0)?;
    vfs.register(ClientId(1), "unity", "scene-metadata-fixture")?;
    let storage = vfs.storage(ClientId(1))?;
    let mut log = Vec::new();
    let registry =
        crate::native::trees::build(storage.as_ref(), "Smoke_Data", &|| Ok(()), &mut log)?;
    let session = Session::start(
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
            unity_version: version.into(),
            identity: crate::player_settings::ApplicationInfo {
                product: "Scene metadata".into(),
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
    assert!(detect(&mut vm, &session.engine).is_some());
    Ok((vm, session, core, probe))
}

#[test]
#[ignore = "requires exact original Linux Mono framework and authored scene/managed package"]
fn unity_mono_scene_metadata_independent_world_and_malformed_abi() -> Result<()> {
    let (root, version) = fixture()?;
    let dir_a = StateDir::new()?;
    let dir_b = StateDir::new()?;
    let (mut avm, a, ca, pa) = world(&root, &version, &dir_a)?;
    let (mut bvm, b, cb, pb) = world(&root, &version, &dir_b)?;
    let t = "ResourcesLifecycleProbe";
    let make = |vm: &mut Runtime, probe, name: &str| -> Result<Value> {
        let name = Value::Object(vm.string(name)?);
        Ok(vm
            .invoke_static(probe, t, "NewRuntime", &[name])?
            .context("guest Scene")?)
    };
    let av = make(&mut avm, pa, "World-A雪")?;
    let bv = make(&mut bvm, pb, "World-B🚀")?;
    let at = avm.find_type(ca, SCENE)?;
    let bt = bvm.find_type(cb, SCENE)?;
    let ai = handle::scene_id(&avm, &at, &av)?;
    let bi = handle::scene_id(&bvm, &bt, &bv)?;
    assert_eq!(
        ai, bi,
        "numeric handle may repeat between different worlds by design"
    );
    assert_ne!(avm.heap.id(), bvm.heap.id());
    let get = |vm: &mut Runtime, probe, value: &Value, name| -> Result<String> {
        let s = vm
            .invoke_static(probe, t, name, &[value.clone()])?
            .context("public Scene string")?;
        Ok(String::from_utf16(&vm.string_value(&s)?)?)
    };
    assert_eq!(get(&mut avm, pa, &av, "LiveName")?, "World-A雪");
    assert_eq!(get(&mut bvm, pb, &bv, "LiveName")?, "World-B🚀");
    assert_eq!(get(&mut avm, pa, &av, "LivePath")?, "");
    assert_eq!(get(&mut bvm, pb, &bv, "LivePath")?, "");
    let m = avm.find_method(ca, MANAGER, CREATE, 3)?;
    assert!(
        avm.invoke(m, &[Value::NativeInt(1 << 20), Value::I32(0), Value::Null])
            .is_err()
    );
    let m = avm.find_method(ca, SCENE, SET, 2)?;
    assert!(
        avm.invoke(
            m,
            &[Value::NativeInt(ai as isize), Value::NativeInt(1 << 20)]
        )
        .is_err()
    );
    let aw = a.engine.world()?;
    let bw = b.engine.world()?;
    assert_eq!(aw.scenes.len(), 2);
    assert_eq!(bw.scenes.len(), 2);
    assert_eq!(aw.scene(ai).unwrap().name, "World-A雪");
    assert_eq!(bw.scene(bi).unwrap().name, "World-B🚀");
    println!(
        "{version}: independent VM/worlds with overlapping handle {ai}, distinct names and no malformed mutation"
    );
    Ok(())
}
