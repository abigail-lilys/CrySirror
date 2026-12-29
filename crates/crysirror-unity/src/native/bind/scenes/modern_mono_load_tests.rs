// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    native::{session, trees},
    player_init::Callback,
    player_settings::ApplicationInfo,
};
use crysirror_core::{
    path::{Mount, VfsPath},
    service::{ClientStorage, StorageMetadata},
};
use std::{collections::BTreeMap, path::PathBuf};

struct SyntheticAssets(BTreeMap<String, Vec<u8>>);
impl ClientStorage for SyntheticAssets {
    fn read(&self, p: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        if p.mount() != Mount::Asset {
            return Err(crysirror_core::Error::NotFound);
        }
        self.0
            .get(p.relative())
            .cloned()
            .ok_or(crysirror_core::Error::NotFound)
    }
    fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
    fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
        Err(crysirror_core::Error::ReadOnly)
    }
    fn metadata(
        &self,
        mount: Mount,
        relative: &str,
    ) -> crysirror_core::Result<Option<StorageMetadata>> {
        if mount != Mount::Asset {
            return Ok(None);
        }
        let size = self.0.get(relative).map(|bytes| bytes.len() as u64);
        let dir = relative.is_empty()
            || self
                .0
                .keys()
                .any(|p| p.starts_with(&format!("{relative}/")));
        Ok((size.is_some() || dir).then_some(StorageMetadata {
            is_directory: dir,
            size,
            created_ms: None,
            modified_ms: None,
            accessed_ms: None,
        }))
    }
    fn list(&self, mount: Mount, prefix: &str) -> crysirror_core::Result<Vec<String>> {
        if mount != Mount::Asset {
            return Ok(vec![]);
        }
        let prefix = if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}/")
        };
        Ok(self
            .0
            .keys()
            .filter_map(|p| p.strip_prefix(&prefix))
            .filter_map(|suffix| suffix.split('/').next())
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect())
    }
}

#[test]
#[ignore = "requires exact original Unity Mono support assemblies and authored level fixture"]
fn unity6_public_additive_load_and_unload_runs_serialized_lifecycle() -> anyhow::Result<()> {
    serialized_lifecycle(false)
}

#[test]
#[ignore = "requires exact original Unity 6000.7.0f1 Linux Mono assemblies and authored quit fixture"]
fn unity607_native_linux_order_guest_quit_reaches_session_exit() -> anyhow::Result<()> {
    serialized_lifecycle(true)
}

fn serialized_lifecycle(quit: bool) -> anyhow::Result<()> {
    let dir = PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let fixture = PathBuf::from(std::env::var("UNITY_LOAD_FIXTURE")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "Unity.Scripting.dll",
        "UnityEngine.ScriptingModule.dll",
        "UnityEngine.CoreModule.dll",
        "UnityEngine.UIModule.dll",
    ] {
        let p = std::env::var_os("UNITY_SUPPORT_DIR")
            .map(PathBuf::from)
            .map(|p| p.join(name))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| dir.join(name));
        if p.is_file() {
            vm.load_assembly(&std::fs::read(p)?)?;
        }
    }
    vm.load_assembly(&std::fs::read(fixture.join("Assembly-CSharp.dll"))?)?;
    let data_dir = "Smoke_Data";
    let names = ["globalgamemanagers", "level0", "level1"];
    let storage = std::sync::Arc::new(SyntheticAssets(
        names
            .into_iter()
            .map(|n| Ok((format!("{data_dir}/{n}"), std::fs::read(fixture.join(n))?)))
            .collect::<anyhow::Result<_>>()?,
    ));
    let mut log = Vec::new();
    let registry = trees::build(storage.as_ref(), data_dir, &|| Ok(()), &mut log)?;
    let callbacks = [("Before", 1), ("After", 0)].map(|(method, phase)| Callback {
        assembly: "Assembly-CSharp".to_owned(),
        namespace: String::new(),
        class: "SceneLoadProbe".to_owned(),
        method: method.to_owned(),
        phase,
    });
    let setup = session::Setup {
        host_font: None,
        script_aliases: Default::default(),
        catalog: Default::default(),
        storage,
        registry,
        data_dir: data_dir.to_owned(),
        unity_version: version.clone(),
        build_scenes: vec![
            "Assets/First.unity".to_owned(),
            "Assets/第二場😀.unity".to_owned(),
        ],
        identity: ApplicationInfo {
            product: "CrySirror Modern Mono Smoke".into(),
            company: "Test".into(),
            version: None,
            cloud_project: None,
            build_guid: None,
            pro_build: None,
        },
        canvas: [1280, 720],
        log,
    };
    let mut player = session::Session::start(&mut vm, setup, &callbacks, 0)?;
    let mut exit = None;
    for f in 1..=12 {
        if let Err(error) = player.update(&mut vm, f * 16) {
            anyhow::bail!(
                "update at frame {f}: {error}\n{:?}\n{}",
                player.take_log(),
                vm.take_output()
            );
        }
        if quit && player.quit_pending()? {
            if let Some(code) = player.finish_quit(&mut vm)? {
                exit = Some((f, code));
                break;
            }
        }
    }
    let output = vm.take_output();
    let markers = output
        .lines()
        .filter_map(|l| l.strip_prefix("CRYS-6:"))
        .collect::<Vec<_>>();
    let mut expected = vec![
        "init.before",
        "a.awake",
        "a.enable",
        "init.after",
        "a.start",
        "a.update",
        "selector.reject",
        "load.queued",
        "load.held",
        "b.awake",
        "b.enable",
        "load.done",
        "b.start",
        "b.update",
        "unload.queued",
        "a.disable",
        "a.destroy",
        "unload.done",
        "pass",
    ];
    if quit {
        expected.extend([
            "request.11",
            "wants.1",
            "request.17",
            "wants.2",
            "b.applicationQuit.1",
            "request.23",
            "wants.3",
            "b.applicationQuit.2",
            "commit",
            "b.disable",
            "b.destroy",
        ]);
        assert_eq!(exit, Some((6, 23)), "{output}\n{:?}", player.take_log());
    }
    assert_eq!(markers, expected, "{}\n{:?}", output, player.take_log());
    if quit {
        let world = player.engine.world()?;
        assert!(world.scenes.is_empty());
        assert_eq!(world.active_scene, 0);
        drop(world);
        print!("{output}");
        println!(
            "serial-quit\t{version}\t{} guest markers and requested code 23",
            markers.len()
        );
        return Ok(());
    }
    let world = player.engine.world()?;
    assert_eq!(world.scenes.len(), 1);
    let scene = world.scene(world.active_scene).unwrap();
    assert_eq!(scene.name, "第二場😀");
    assert!(scene.loaded && scene.roots.len() == 1);
    drop(world);
    let core = vm
        .assemblies()
        .find(|(_, a)| a.name == "UnityEngine.CoreModule")
        .unwrap()
        .0;
    let span_ty = vm
        .assemblies()
        .find_map(|(a, _)| {
            vm.find_type(a, "UnityEngine.Bindings.ManagedSpanWrapper")
                .ok()
        })
        .unwrap();
    let params_ty = vm.find_type(core, "UnityEngine.SceneManagement.LoadSceneParameters")?;
    let load = vm.find_method(
        core,
        "UnityEngine.SceneManagement.SceneManagerAPIInternal",
        "LoadSceneAsyncNameIndexInternal_Injected",
        4,
    )?;
    let span = vm.default_value(&span_ty)?;
    let params = vm.default_value(&params_ty)?;
    let buf = vm.new_array(span_ty, vec![span])?;
    let flags = vm.new_array(params_ty, vec![params])?;
    let _buf = vm.root(buf)?;
    let _flags = vm.root(flags)?;
    let elem = |array| {
        Value::ByRef(crysirror_dotnet::clr::value::ManagedByRef::ArrayElement { array, index: 0 })
    };
    let span = elem(buf);
    let flags = elem(flags);
    let arg = [span.clone(), Value::I32(0), flags.clone(), Value::I32(0)];
    let short = vm.allocate_domain_storage(2, 2)?;
    for (address, units) in [(1, 1), (short as isize, 2), (short as isize, -1)] {
        crate::native::bind::extras::put_fields(
            &mut vm,
            &span,
            &[
                ("begin", Value::NativeInt(address)),
                ("length", Value::I32(units)),
            ],
        )?;
        assert!(
            vm.invoke(load.clone(), &arg).is_err(),
            "invalid guest span was accepted"
        );
    }
    crate::native::bind::extras::put_fields(
        &mut vm,
        &span,
        &[("begin", Value::NativeInt(1)), ("length", Value::I32(0))],
    )?;
    assert_eq!(
        vm.invoke(load, &arg)?,
        Some(Value::NativeInt(0)),
        "empty explicit name fell back to valid index"
    );
    assert!(player.engine.scene_requests.lock().unwrap().is_empty());
    print!("{output}");
    println!(
        "serialized-lifecycle\t{version}\t{} ordered guest markers",
        markers.len()
    );
    Ok(())
}
