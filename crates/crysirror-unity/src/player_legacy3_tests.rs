// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    native::render,
    player::{Backend, Live, prepare},
};
use crysirror_core::service::{InputFrame, buttons};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

struct Fixture {
    root: PathBuf,
    saves: Mutex<BTreeMap<String, Vec<u8>>>,
    overrides: Mutex<BTreeMap<String, Vec<u8>>>,
    read_assets: Mutex<Vec<String>>,
}
impl Fixture {
    fn storage(root: &Path) -> Arc<Fixture> {
        Arc::new(Fixture {
            root: root.into(),
            saves: Mutex::default(),
            overrides: Mutex::default(),
            read_assets: Mutex::default(),
        })
    }
}
impl ClientStorage for Fixture {
    fn open_read(&self, path: &VfsPath) -> crysirror_core::Result<Arc<dyn AssetReader>> {
        if path.mount() == Mount::Asset {
            self.open_asset(path)
        } else {
            Err(Error::Unsupported("capability read stream"))
        }
    }

    fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
        if path.mount() == Mount::Save {
            return self
                .saves
                .lock()
                .unwrap()
                .get(path.relative())
                .cloned()
                .ok_or(Error::NotFound);
        }
        self.read_assets
            .lock()
            .unwrap()
            .push(path.relative().to_owned());
        if let Some(buffer) = self.overrides.lock().unwrap().get(path.relative()) {
            return Ok(buffer.clone());
        }
        fs::read(self.root.join(path.relative())).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                Error::NotFound
            } else {
                Error::Invalid("format-8 fixture read")
            }
        })
    }
    fn write_atomic(&self, path: &VfsPath, data: &[u8]) -> crysirror_core::Result<()> {
        assert_eq!(path.mount(), Mount::Save);
        self.saves
            .lock()
            .unwrap()
            .insert(path.relative().to_owned(), data.to_vec());
        Ok(())
    }
    fn remove(&self, path: &VfsPath) -> crysirror_core::Result<()> {
        assert_eq!(path.mount(), Mount::Save);
        self.saves.lock().unwrap().remove(path.relative());
        Ok(())
    }
    fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
        Ok(vec![])
    }
}

fn fixture() -> Result<(PathBuf, Config)> {
    let root = PathBuf::from(env::var_os("UNITY_3_FORMAT8_BOOT").context("UNITY_3_FORMAT8_BOOT")?);
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    Ok((root, config))
}

#[test]
#[ignore = "compile and build fixture.py with the exact original 3.0.0f5 or 3.1.0f4 Win32 Mono frameworks; set UNITY_3_FORMAT8_BOOT"]
fn original_compact3_boots_authored_format8_player() -> Result<()> {
    let (root, config) = fixture()?;
    verify_authored_scene_boot(root, config, None)
}

#[test]
#[ignore = "set UNITY_EARLY_5_MAIN_DATA and UNITY_QA_STATE to the original Win64 fixture and scratch state"]
fn original_early5_boots_main_data_with_wide_pointers() -> Result<()> {
    use crysirror_core::state::ClientId;

    const DATA: &str = "CrySirrorLifecycleSmoke_Data";
    let root = PathBuf::from(env::var_os("UNITY_EARLY_5_MAIN_DATA").context("UNITY_EARLY_5_MAIN_DATA")?);
    let state = PathBuf::from(env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(&root, &state)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "original-mainData5")?;
    let storage = vfs.storage(client)?;

    let engine = storage.open_asset(&VfsPath::new(Mount::Asset, &format!("{DATA}/Managed/UnityEngine.dll"))?)?;
    let main = storage.open_asset(&VfsPath::new(Mount::Asset, &format!("{DATA}/mainData"))?)?;
    assert_eq!(probe_historical_standalone(engine.clone(), main.clone())?, Some([320, 240]));
    assert_eq!(probe_unity3_standalone(engine, main.clone())?, None);
    let player_file = SerializedFile::open(main)?;
    let atlas = storage.open_asset(&VfsPath::new(Mount::Asset, &format!("{DATA}/Resources/unity default resources"))?)?;
    let atlas = SerializedFile::open(atlas)?;
    let (writer, count) = match player_file.unity_version.as_str() {
        "5.0.4f1" => ("5.0.1p3", 80),
        "5.1.5f1" => ("5.1.0b5", 81),
        "5.2.5f1" => ("5.2.1p3", 82),
        release => anyhow::bail!("unexpected stock fixture release {release}"),
    };
    assert_eq!((atlas.format, atlas.platform, atlas.unity_version.as_str()), (15, 5, writer));
    assert_eq!(atlas.objects.len(), count);
    let script = atlas.objects.iter().find(|info| info.class_id == id::MONO_BEHAVIOUR).context("stock script")?;
    assert!(script.type_id < 0 && atlas.tree(script).is_none());
    assert_eq!(atlas.object(10202).context("stock Cube")?.class_id, id::MESH);

    let config = Config { data_dir: DATA.into(), canvas: None, backend: Backend::Mono };
    let mut live = Live::start(prepare(config, storage, Cancellation::default())?, 0)?;
    assert_eq!(live.receiver_count, 1);
    assert_eq!(live.startup_callbacks, 2);
    let session = live.session.as_mut().context("native Unity 5 session")?;
    let mut vm = live.domain.lock()?;
    let clears = |session: &crate::native::session::Session, vm: &mut crysirror_dotnet::clr::Runtime| -> Result<_> {
        Ok(render::frame(&session.engine, vm)?.clears)
    };
    assert_eq!(clears(session, &mut vm)?, [(0, [0., 0., 320., 240.], [0, 0, 255, 255])]);
    session.update(&mut vm, 16)?;
    session.update(&mut vm, 32)?;
    assert_eq!(clears(session, &mut vm)?, [(0, [0., 0., 320., 240.], [0, 255, 0, 255])]);
    assert!(session.quit_pending()?);
    assert_eq!(session.finish_quit(&mut vm)?, Some(0));
    let log = session.take_log();
    let markers: Vec<_> = log.iter().filter_map(|line| line.split_once("CRYS5MAIN:").map(|(_, marker)| marker)).collect();
    let startup = if player_file.unity_version == "5.2.5f1" {
        ["callback.1", "awake.1", "enable.1", "loaded.0", "callback.2"]
    } else {
        ["awake.1", "enable.1", "loaded.0", "callback.2", "callback.1"]
    };
    let later = [
        "start.1", "update.1", "awake.2", "enable.2", "loaded.1",
        "start.2", "update.2", "quit.2",
    ];
    assert_eq!(markers, [startup.as_slice(), later.as_slice()].concat(), "{log:?}");
    let files = session.engine.files()?;
    assert!(files.files.iter().any(|entry| entry.name == "maindata"));
    assert!(files.files.iter().any(|entry| entry.name == "level0"));
    assert!(files.files.iter().all(|entry| entry.name != "globalgamemanagers"));
    eprintln!("{}: original Mono CIL, exact wide mainData/level0, 13 lifecycle markers and camera clears", session.engine.unity_version);
    Ok(())
}

#[test]
#[ignore = "set UNITY_32_33_BOOT to a 3.2.0f4 or 3.3.0f4 Win32 fixture"]
fn original_32_or_33_language_redirect_requires_matched_player() -> Result<()> {
    use crysirror_dotnet::clr::Runtime;
    let dir = PathBuf::from(env::var("UNITY_32_33_BOOT")?).join("Fixture_Data/Managed");
    let mut vm = Runtime::with_game_config(Default::default());
    let load = |vm: &mut Runtime, name: &str| -> Result<usize> {
        Ok(vm.load_assembly(&fs::read(dir.join(format!("{name}.dll")))?)?)
    };
    let core = load(&mut vm, "mscorlib")?;
    vm.select_core_library_types(core, &[])?;
    let system = load(&mut vm, "System")?;
    vm.select_managed_framework_assembly(system)?;
    let mut refs = Vec::new();
    for name in ["Boo.Lang", "UnityScript.Lang"] {
        let requester = load(&mut vm, name)?;
        for r in &vm.assembly(requester)?.references {
            let identity = r.identity()?;
            if identity.version == [2, 0, 5, 0] {
                assert!(vm.resolve_assembly_reference(requester, r.token).is_err());
                refs.push((requester, r.token, identity));
            }
        }
    }
    assert_eq!(refs.len(), 3);
    load(&mut vm, "UnityEngine")?;
    for (requester, token, requested) in refs {
        assert!(vm.resolve_assembly_identity(&requested).is_err());
        let binding = vm.resolve_assembly_reference(requester, token)?;
        assert_eq!(binding.requested(), &requested);
        assert_eq!(binding.effective().name, requested.name);
        assert_eq!(binding.effective().version, [2, 0, 0, 0]);
        if requested.name == "system" {
            assert_eq!(binding.assembly_id(), Some(system));
        } else {
            assert!(binding.is_intrinsic());
        }
    }
    Ok(())
}

#[test]
#[ignore = "set UNITY_32_33_BOOT to a 3.2.0f4 or 3.3.0f4 Win32 fixture"]
fn original_32_or_33_boots_authored_player() -> Result<()> {
    let root = PathBuf::from(env::var_os("UNITY_32_33_BOOT").context("UNITY_32_33_BOOT")?);
    let storage = Fixture::storage(&root);
    let engine = storage.open_asset(&VfsPath::new(Mount::Asset, "Fixture_Data/Managed/UnityEngine.dll")?)?;
    let main = storage.open_asset(&VfsPath::new(Mount::Asset, "Fixture_Data/mainData")?)?;
    let version = SerializedFile::open(main.clone())?.unity_version;
    assert!(matches!(version.as_str(), UNITY_32 | UNITY_33));
    assert_eq!(probe_historical_standalone(engine.clone(), main.clone())?, Some([320, 240]));
    assert_eq!(probe_unity3_win32(engine, main)?, Some([320, 240]));
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    verify_authored_scene_boot(root, config, Some(&version))
}

#[test]
#[ignore = "build an original Unity 3.4.2f3 Win64 format-8 or format-9 fixture and set UNITY_34_BOOT"]
fn original_34_boots_authored_player() -> Result<()> {
    let root = PathBuf::from(env::var_os("UNITY_34_BOOT").context("UNITY_34_BOOT")?);
    let assets = Fixture::storage(&root);
    let engine = assets.open_asset(&VfsPath::new(Mount::Asset, "Fixture_Data/Managed/UnityEngine.dll")?)?;
    let main = assets.open_asset(&VfsPath::new(Mount::Asset, "Fixture_Data/mainData")?)?;
    assert_eq!(probe_unity3_standalone(engine.clone(), main.clone())?, Some([320, 240]));
    assert_eq!(probe_unity3_win32(engine, main)?, None);
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    verify_authored_scene_boot(root, config, Some(UNITY_34))
}

#[test]
#[ignore = "build the format-9 fixture with the original Unity 3.5.7f6 Win64 Mono DLLs and set UNITY_35_FORMAT9_BOOT"]
fn original_35_boots_authored_format9_player() -> Result<()> {
    let root = PathBuf::from(env::var_os("UNITY_35_FORMAT9_BOOT").context("UNITY_35_FORMAT9_BOOT")?);
    let assets = Fixture::storage(&root);
    let engine = assets.open_asset(&VfsPath::new(Mount::Asset, "Fixture_Data/Managed/UnityEngine.dll")?)?;
    let main = assets.open_asset(&VfsPath::new(Mount::Asset, "Fixture_Data/mainData")?)?;
    assert_eq!(probe_unity3_standalone(engine.clone(), main.clone())?, Some([320, 240]));
    assert_eq!(probe_unity3_win32(engine, main)?, None);
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    verify_authored_scene_boot(root, config, Some(UNITY_35))
}

#[test]
#[ignore = "build the format-9 fixture with original Unity 4.0.1f2 Win64 Mono DLLs and set UNITY_40_FORMAT9_BOOT"]
fn original_40_boots_authored_format9_player() -> Result<()> {
    let root = PathBuf::from(env::var_os("UNITY_40_FORMAT9_BOOT").context("UNITY_40_FORMAT9_BOOT")?);
    let storage = Fixture::storage(&root);
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    let engine = storage.open_asset(&VfsPath::new(Mount::Asset, "Fixture_Data/Managed/UnityEngine.dll")?)?;
    let main = storage.open_asset(&VfsPath::new(Mount::Asset, "Fixture_Data/mainData")?)?;
    assert_eq!(probe_historical_standalone(engine.clone(), main.clone())?, Some([320, 240]));
    assert_eq!(probe_unity3_standalone(engine, main)?, None);
    verify_authored_scene_boot(root, config, Some(UNITY_40))
}

#[test]
#[ignore = "build a Unity 4.2.2f1 or 4.3.4f1 Win64 format-9 fixture and set UNITY_42_43_FORMAT9_BOOT"]
fn original_42_or_43_boots_authored_format9_player() -> Result<()> {
    let root = PathBuf::from(env::var_os("UNITY_42_43_FORMAT9_BOOT").context("UNITY_42_43_FORMAT9_BOOT")?);
    let assets = Fixture::storage(&root);
    let engine = assets.open_asset(&VfsPath::new(Mount::Asset, "Fixture_Data/Managed/UnityEngine.dll")?)?;
    let main = assets.open_asset(&VfsPath::new(Mount::Asset, "Fixture_Data/mainData")?)?;
    let release = SerializedFile::open(main.clone())?.unity_version;
    assert!(matches!(release.as_str(), UNITY_42 | UNITY_43));
    assert_eq!(probe_historical_standalone(engine.clone(), main.clone())?, Some([320, 240]));
    assert_eq!(probe_unity3_standalone(engine, main)?, None);
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    verify_authored_scene_boot(root, config, Some(&release))
}

#[test]
#[ignore = "build a Unity 4.1.5f1, 4.5.5f1 or 4.6.9f1 Win64 format-9 fixture and set UNITY_41_45_46_BOOT"]
fn original_41_45_or_46_boots_authored_player() -> Result<()> {
    let root = PathBuf::from(env::var_os("UNITY_41_45_46_BOOT").context("UNITY_41_45_46_BOOT")?);
    let assets = Fixture::storage(&root);
    let engine = assets.open_asset(&VfsPath::new(Mount::Asset, "Fixture_Data/Managed/UnityEngine.dll")?)?;
    let main = assets.open_asset(&VfsPath::new(Mount::Asset, "Fixture_Data/mainData")?)?;
    let release = SerializedFile::open(main.clone())?.unity_version;
    assert!(matches!(release.as_str(), UNITY_41 | UNITY_45 | UNITY_46));
    assert_eq!(probe_historical_standalone(engine.clone(), main.clone())?, Some([320, 240]));
    assert_eq!(probe_unity3_standalone(engine, main)?, None);
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    verify_authored_scene_boot(root, config, Some(&release))
}

#[test]
#[ignore = "build the format-9 fixture with the original Unity 4.7.2f1 Win64 development Mono DLLs and set UNITY_47_FORMAT9_BOOT"]
fn original_47_boots_authored_format9_player() -> Result<()> {
    let root = PathBuf::from(env::var_os("UNITY_47_FORMAT9_BOOT").context("UNITY_47_FORMAT9_BOOT")?);
    let assets = Fixture::storage(&root);
    let engine = assets.open_asset(&VfsPath::new(Mount::Asset, "Fixture_Data/Managed/UnityEngine.dll")?)?;
    let main = assets.open_asset(&VfsPath::new(Mount::Asset, "Fixture_Data/mainData")?)?;
    assert_eq!(probe_historical_standalone(engine.clone(), main.clone())?, Some([320, 240]));
    assert_eq!(probe_unity3_standalone(engine, main)?, None);
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    verify_authored_scene_boot(root, config, Some(UNITY_47))
}

#[test]
#[ignore = "generate one historical scene fixture and set UNITY_LEGACY_CAMERA_BOOT"]
fn original_historical_cameras_use_public_projection_methods() -> Result<()> {
    assert_eq!(historical_public_probe("UNITY_LEGACY_CAMERA_BOOT", "ProbeCamera")?, "ok");
    Ok(())
}

#[test]
#[ignore = "generate one historical scene fixture and set UNITY_LEGACY_SHORTCUT_BOOT"]
fn original_historical_component_shortcuts_search_only_the_direct_owner() -> Result<()> {
    assert_eq!(historical_public_probe("UNITY_LEGACY_SHORTCUT_BOOT", "ProbeShortcuts")?, "ok");
    Ok(())
}

fn historical_public_probe(fixture_var: &str, probe: &str) -> Result<String> {
    let root = PathBuf::from(env::var_os(fixture_var).with_context(|| fixture_var.to_owned())?);
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    let live = Live::start(prepare(config, Fixture::storage(&root), Cancellation::default())?, 0)?;
    let engine = &live.session.as_ref().context("native scene")?.engine;
    let mut vm = live.domain.lock()?;
    invoke_historical_probe(engine, &mut vm, probe)
}

fn invoke_historical_probe(
    engine: &crate::native::Engine,
    vm: &mut crysirror_dotnet::clr::Runtime,
    probe: &str,
) -> Result<String> {
    use crysirror_dotnet::clr::Value;
    let (module, receiver) = {
        let world = engine.world()?;
        let script = world.objects.values()
            .find(|object| matches!(object.kind, crate::native::world::Kind::Script(_)))
            .context("fixture script")?;
        (script.ty.assembly, Value::Object(script.wrapper.object()))
    };
    let probe = vm.find_method(module, "HistoricalFixture.First", probe, 0)?;
    let result = vm.invoke(probe, &[receiver])?.context("historical probe result")?;
    Ok(crate::native::text(vm, &result)?)
}

#[test]
#[ignore = "generate the original Win64 fixture with --builtin-mesh and set UNITY_4_STOCK_MESH_BOOT"]
fn original_win64_stock_mesh_reaches_the_world_model_upload() -> Result<()> {
    let root = PathBuf::from(env::var_os("UNITY_4_STOCK_MESH_BOOT").context("UNITY_4_STOCK_MESH_BOOT")?);
    verify_original_rigid_cube_upload(root)
}

#[test]
#[ignore = "generate the verified Unity 4.0–4.2 Win64 fixture with --builtin-mesh and set UNITY_4_STOCK_MESH_BOOT"]
fn original_early4_decodes_each_stock_mesh_payload() -> Result<()> {
    let root = PathBuf::from(env::var_os("UNITY_4_STOCK_MESH_BOOT").context("UNITY_4_STOCK_MESH_BOOT")?);
    let bytes = fs::read(root.join("Fixture_Data/Resources/unity default resources"))?;
    let stock = SerializedFile::open(crysirror_resource::io::memory(bytes))?;
    let (release, count) = match stock.unity_version.as_str() {
        "4.0.0b12" => (UNITY_40, 9),
        "4.1.0b3" => (UNITY_41, 9),
        "4.2.0f1" => (UNITY_42, 10),
        _ => anyhow::bail!("unexpected Unity 4 stock fixture {}", stock.unity_version),
    };
    assert!(matches_builtin_mesh(&stock, release));
    let layout = rigid_mesh_layout(release).context("original early Unity 4 layout")?;
    let meshes: Vec<_> = stock.objects.iter().filter(|info| info.class_id == crate::class_id::MESH).collect();
    assert_eq!(meshes.len(), count);
    for info in meshes {
        let decoded = crate::classes::Mesh::read_historical_rigid(&stock.bytes(info)?, layout)
            .with_context(|| format!("original stock Mesh {}", info.path_id))?;
        assert!(!decoded.geometry.positions.is_empty());
        assert!(!decoded.geometry.indices.is_empty());
        assert_eq!(decoded.geometry.positions.len(), decoded.geometry.normals.len());
        assert_eq!(decoded.geometry.positions.len(), decoded.geometry.tangents.len());
    }
    Ok(())
}

#[test]
#[ignore = "generate the original 3.5.7f6 Win64 fixture with --builtin-mesh and set UNITY_35_STOCK_MESH_BOOT"]
fn original_35_stock_mesh_reaches_the_world_model_upload() -> Result<()> {
    let root = PathBuf::from(env::var_os("UNITY_35_STOCK_MESH_BOOT").context("UNITY_35_STOCK_MESH_BOOT")?);
    verify_original_rigid_cube_upload(root)
}

fn verify_original_rigid_cube_upload(root: PathBuf) -> Result<()> {
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    let mut live = Live::start(prepare(config, Fixture::storage(&root), Cancellation::default())?, 0)?;
    let s = live.session.as_mut().context("historical mesh native world")?;
    let mut vm = live.domain.lock()?;
    assert_eq!(invoke_historical_probe(&s.engine, &mut vm, "ProbeStockGeometry")?, "ok");
    assert_stock_cube_upload(s, &mut vm)
}

#[test]
#[ignore = "generate the original Win64 Unity 5 fixture with --stock-resources and set UNITY_5_STOCK_MESH_BOOT"]
fn original_format15_stock_mesh_reaches_the_world_model_upload() -> Result<()> {
    verify_stock_mesh_boot(15)
}

#[test]
#[ignore = "generate the original Win64 Unity 5.5/5.6 fixture with --stock-resources and set UNITY_5_STOCK_MESH_BOOT"]
fn original_format17_stock_mesh_reaches_the_world_model_upload() -> Result<()> {
    verify_stock_mesh_boot(17)
}

fn verify_stock_mesh_boot(format: u32) -> Result<()> {
    const DATA: &str = "CrySirrorLifecycleSmoke_Data";
    let root = PathBuf::from(env::var_os("UNITY_5_STOCK_MESH_BOOT").context("UNITY_5_STOCK_MESH_BOOT")?);
    let storage = Fixture::storage(&root);
    let config = Config { data_dir: DATA.into(), canvas: None, backend: Backend::Mono };
    let mut live = Live::start(prepare(config, storage, Cancellation::default())?, 0)?;
    let first = live.update(16)?;
    assert!(first.contains("CRYS5STOCK: ready"), "{first}");
    let stock = SerializedFile::open(crysirror_resource::io::memory(fs::read(
        root.join(DATA).join("Resources/unity default resources"),
    )?))?;
    assert_eq!(stock.format, format);
    let stock_meshes = stock.objects.iter().filter(|object| object.class_id == crate::class_id::MESH);
    assert_eq!(stock_meshes.clone().count(), 13);
    for object in stock_meshes {
        let decoded = crate::classes::Mesh::read_historical_rigid(
            &stock.bytes(object)?,
            crate::classes::HistoricalMeshLayout::Unity5,
        ).with_context(|| format!("stock Mesh {}", object.path_id))?;
        assert!(!decoded.geometry.positions.is_empty());
        assert!(!decoded.geometry.indices.is_empty());
    }
    let s = live.session.as_mut().context("Unity 5 stock mesh native world")?;
    let mut vm = live.domain.lock()?;
    assert_stock_cube_upload(s, &mut vm)
}

fn assert_stock_cube_upload(s: &mut crate::native::session::Session, vm: &mut crysirror_dotnet::clr::Runtime) -> Result<()> {
    use crysirror_core::{
        service::{FileSystem, HostServices},
        state::{ClientId, Command},
    };
    struct ModelHost {
        models: Vec<Vec<u8>>,
        world: Vec<serde_json::Value>,
    }
    impl FileSystem for ModelHost {
        fn read(&mut self, _: ClientId, _: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            Err(Error::NotFound)
        }
        fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
            Err(Error::ReadOnly)
        }
    }
    impl HostServices for ModelHost {
        fn now_ms(&self) -> u64 { 0 }
        fn submit(&mut self, _: ClientId, _: &[Command]) -> crysirror_core::Result<()> { Ok(()) }
        fn submit_engine(&mut self, _: ClientId, id: u32, data: &[u8]) -> crysirror_core::Result<()> {
            if id == 1 {
                self.world.push(serde_json::from_slice(data).map_err(|e| Error::Io(e.to_string()))?);
            }
            Ok(())
        }
        fn upload_model(&mut self, _: ClientId, id: u32, data: &[u8]) -> crysirror_core::Result<VfsPath> {
            self.models.push(data.to_vec());
            VfsPath::new(Mount::Asset, &format!("models/stock-{id}.glb"))
        }
    }

    let mut host = ModelHost { models: vec![], world: vec![] };
    s.present(vm, &mut host, ClientId(4))?;
    let [glb] = host.models.as_slice() else {
        anyhow::bail!(
            "expected one world model upload for the original stock Cube, got {}: {:?}",
            host.models.len(), s.take_log()
        );
    };
    assert_eq!(&glb[..4], b"glTF");
    let json_bytes = u32::from_le_bytes(glb[12..16].try_into()?) as usize;
    let doc: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_bytes])?;
    let primitive = &doc["meshes"][0]["primitives"][0];
    let position = primitive["attributes"]["POSITION"].as_u64().context("mesh POSITION")? as usize;
    let indices = primitive["indices"].as_u64().context("mesh indices")? as usize;
    assert_eq!(doc["accessors"][position]["count"], 24);
    assert_eq!(doc["accessors"][indices]["count"], 36);
    assert!(host.world.iter().any(|batch| batch["world"].as_array().is_some_and(|ops| {
        ops.iter().any(|op| op["op"] == "spawn")
    })));
    eprintln!("{}: original stock Cube reached world upload with 24 vertices and 36 indices", s.engine.unity_version);
    Ok(())
}

#[test]
#[ignore = "generate an original historical scene fixture with --script-fields and set UNITY_LEGACY_SCALAR_BOOT"]
fn original_historical_loads_typed_mono_behaviour_scalars() -> Result<()> {
    let root = PathBuf::from(env::var_os("UNITY_LEGACY_SCALAR_BOOT").context("UNITY_LEGACY_SCALAR_BOOT")?);
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    verify_authored_scene_boot(root, config, None)
}

#[test]
#[ignore = "generate an invalid --script-fields fixture and set UNITY_LEGACY_SCALAR_INVALID and UNITY_LEGACY_SCALAR_ERROR"]
fn original_historical_rejects_corrupt_mono_behaviour_scalars() -> Result<()> {
    let root = PathBuf::from(env::var_os("UNITY_LEGACY_SCALAR_INVALID").context("UNITY_LEGACY_SCALAR_INVALID")?);
    let expected = env::var("UNITY_LEGACY_SCALAR_ERROR").context("UNITY_LEGACY_SCALAR_ERROR")?;
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    let prepared = prepare(config, Fixture::storage(&root), Cancellation::default())?;
    let Err(error) = Live::start(prepared, 0) else {
        anyhow::bail!("corrupt historical MonoBehaviour reached startup");
    };
    assert!(format!("{error:#}").contains(&expected), "{error:#}");
    Ok(())
}

#[test]
#[ignore = "generate one historical scene fixture and set UNITY_LEGACY_TAG_BOOT"]
fn original_historical_tags_preserve_registration_order_and_activity() -> Result<()> {
    let root = PathBuf::from(env::var_os("UNITY_LEGACY_TAG_BOOT").context("UNITY_LEGACY_TAG_BOOT")?);
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    let mut live = Live::start(prepare(config, Fixture::storage(&root), Cancellation::default())?, 0)?;
    let mut vm = live.domain.lock()?;
    let module = vm.assemblies().find(|(_, assembly)| assembly.name == "FixtureRoot")
        .context("historical fixture assembly")?.0;
    let probe = vm.invoke_static(module, "HistoricalFixture.Tags", "Probe", &[])?
        .context("tag probe result")?;
    assert_eq!(crate::native::text(&vm, &probe)?, "ok");
    let session = live.session.as_mut().context("native scene")?;
    session.update(&mut vm, 16)?;
    let cleared = vm.invoke_static(module, "HistoricalFixture.Tags", "SceneTagsCleared", &[])?
        .context("scene tag cleanup result")?;
    assert_eq!(cleared.as_i32()?, 1);
    Ok(())
}

#[test]
#[ignore = "generate the 3.5.7f6 fixture with --audio and set UNITY_35_AUDIO_BOOT"]
fn original_35_audio_source_plays_authored_pcm() -> Result<()> {
    use crate::native::bind::audio::{loading, output};
    use crysirror_dotnet::clr::Value;
    let root = PathBuf::from(env::var_os("UNITY_35_AUDIO_BOOT").context("UNITY_35_AUDIO_BOOT")?);
    let config = Config {
        data_dir: "Fixture_Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    let live = Live::start(prepare(config, Fixture::storage(&root), Cancellation::default())?, 0)?;
    let e = &live.session.as_ref().context("native audio world")?.engine;
    let mut vm = live.domain.lock()?;
    let module = crate::player_objects::original_unity3_engine(&vm, UNITY_35)
        .context("original 3.5 player module")?;
    let (id, receiver) = {
        let world = e.world()?;
        let (id, obj) = world.objects.iter().find(|(_, obj)| obj.class == 82)
            .context("fixture AudioSource")?;
        (*id, Value::Object(obj.wrapper.object()))
    };
    let owner = "UnityEngine.AudioSource";
    let clip = vm.invoke(vm.find_method(module, owner, "get_clip", 0)?, &[receiver.clone()])?
        .context("fixture AudioClip")?;
    let clip_id = e.world()?.id(&clip)?;
    loading::preload(e, clip_id)?;
    let sample_count = vm.find_method(module, "UnityEngine.AudioClip", "get_samples", 0)?;
    assert_eq!(vm.invoke(sample_count, &[clip.clone()])?, Some(Value::I32(128)));
    let mut decoder = output::clip_decoder(e, clip_id)?;
    assert_eq!(decoder.sample_rate(), 44100);
    let mut frames = [[0.0; 2]; 128];
    assert_eq!(decoder.read(&mut frames)?, 128);
    assert!(frames[0].iter().all(|sample| *sample > 0.1));
    assert!(frames[1].iter().all(|sample| *sample < -0.1));

    let one_shot = vm.find_method(module, owner, "PlayOneShot", 2)?;
    vm.invoke(one_shot, &[receiver.clone(), clip, Value::F32(0.5)])?;
    assert_eq!(e.audio()?.voices.get(&id).context("one-shot voice")?.outstanding_shots, 1);
    let stop = vm.find_method(module, owner, "Stop", 0)?;
    vm.invoke(stop, &[receiver])?;
    assert_eq!(e.audio()?.voices.get(&id).context("stopped voice")?.outstanding_shots, 0);
    Ok(())
}

fn verify_authored_scene_boot(root: PathBuf, config: Config, expected_version: Option<&str>) -> Result<()> {
    let storage = Fixture::storage(&root);
    let mut live = Live::start(
        prepare(config, storage.clone(), Cancellation::default())?,
        0,
    )?;
    assert_eq!(live.scene_name, "Assets/First.unity");
    assert_eq!(live.receiver_count, 1);
    assert!(
        !storage
            .read_assets
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.ends_with("/level0"))
    );

    let session = live.session.as_mut().context("native world")?;
    let mut vm = live.domain.lock()?;
    let script = vm
        .assemblies()
        .find(|(_, a)| a.name == "FixtureRoot")
        .map(|(id, _)| id)
        .context("script assembly")?;
    let trace = |vm: &mut crysirror_dotnet::clr::Runtime| -> Result<String> {
        let value = vm
            .invoke_static(script, "HistoricalFixture.First", "ReadTrace", &[])?
            .context("marker")?;
        Ok(crate::native::text(vm, &value)?)
    };
    assert_eq!(trace(&mut vm)?, "ARE0", "{:?}", session.take_log());
    let render_a = render::frame(&session.engine, &mut vm)?;
    assert_eq!(
        render_a.clears,
        vec![(0, [0., 0., 320., 240.], [0, 0, 255, 255])]
    );
    session.update(&mut vm, 16)?;
    assert_eq!(trace(&mut vm)?, "ARE0SU");
    session.engine.input()?.receive(
        InputFrame {
            buttons_pressed: buttons::SPACE,
            buttons_down: buttons::SPACE,
            ..Default::default()
        },
        240.,
    );
    session.update(&mut vm, 32)?;
    assert_eq!(trace(&mut vm)?, "ARE0SUUK");
    session.engine.input()?.receive(InputFrame::default(), 240.);
    session.update(&mut vm, 48)?;
    assert_eq!(trace(&mut vm)?, "ARE0SUUKDXBF1TW");
    assert!(
        storage
            .read_assets
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.ends_with("/level0"))
    );

    let render_b = render::frame(&session.engine, &mut vm)?;
    assert_eq!(
        render_b.clears,
        vec![(0, [0., 0., 320., 240.], [0, 255, 0, 255])]
    );
    session.engine.input()?.receive(
        InputFrame {
            buttons_pressed: buttons::ESCAPE,
            buttons_down: buttons::ESCAPE,
            ..Default::default()
        },
        240.,
    );
    session.update(&mut vm, 64)?;
    assert!(session.quit_pending()?);
    assert_eq!(session.finish_quit(&mut vm)?, Some(0));
    assert_eq!(
        trace(&mut vm)?,
        "ARE0SUUKDXBF1TWWVQdx",
        "{:?}",
        session.take_log()
    );
    {
        let world = session.engine.world()?;
        assert!(world.scenes.is_empty());
        assert!(
            world
                .objects
                .values()
                .all(|o| matches!(o.kind, crate::native::world::Kind::Asset(_))),
            "historical scene teardown left live scene objects"
        );
    }
    let version = session.engine.unity_version.clone();
    if let Some(expected) = expected_version {
        assert_eq!(version, expected);
    }
    let weak = Arc::downgrade(&session.engine);
    drop(vm);
    drop(live); // the real public Player drops Live after accepted quit, too
    assert!(
        weak.upgrade().is_none(),
        "session/asset cache survived Player shutdown"
    );
    let state = storage.saves.lock().unwrap();
    assert_eq!(state.len(), 1);
    let prefs = state.values().next().unwrap();
    assert!(prefs.starts_with(b"CSUPREF1"));
    let marker: Vec<_> = "ARE0SUUKDXBF1TWWVQdx"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert!(prefs.windows(marker.len()).any(|part| part == marker));
    assert!(
        !storage
            .read_assets
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.ends_with("/globalgamemanagers"))
    );

    eprintln!(
        "{}: authored mainData scene A and level0 scene B, official DLLs; ARE0SUUKDXBF1TWWVQdx; TextAsset/keyboard/clear blue→green/exit 0",
        version
    );
    Ok(())
}

#[test]
fn compact3_format8_class_decoders_do_not_consume_guessed_script_fields() -> Result<()> {
    // Exact original MonoBehaviour prefix; future serializer tails require
    // proved class layout and cannot silently be dropped.
    let mut mb = Vec::new();
    mb.extend([0, 1].into_iter().flat_map(i32::to_le_bytes));
    mb.extend([1, 0, 0, 0]);
    mb.extend([0, 5, 0].into_iter().flat_map(i32::to_le_bytes));
    assert_eq!(
        decode(id::MONO_BEHAVIOUR, &mb)?.pptr("m_Script"),
        Some(PPtr {
            file_id: 0,
            path_id: 5
        })
    );
    mb.extend([0x42, 0, 0, 0]);
    assert!(
        decode(id::MONO_BEHAVIOUR, &mb)
            .unwrap_err()
            .to_string()
            .contains("managed fields")
    );
    assert!(
        decode(999, &[])
            .unwrap_err()
            .to_string()
            .contains("unsupported")
    );
    assert!(!plain_dll("../FixtureRoot.dll"));
    assert!(!plain_dll("C:\\FixtureRoot.dll"));
    assert!(!plain_dll("foo\0.dll"));
    Ok(())
}

#[test]
#[ignore = "set UNITY_3_FORMAT8_BOOT and build fixture.py with --compare-profiles"]
fn original_compact3_format8_rejects_editor_wrong_module_and_scene() -> Result<()> {
    let (root, config) = fixture()?;
    let storage = Fixture::storage(&root);
    let main_path = "Fixture_Data/mainData";
    let main_bytes = fs::read(root.join(main_path))?;
    let mut editor = main_bytes.clone();
    let len = u32::from_be_bytes(editor[..4].try_into()?) as usize;
    let footer = editor.len() - len;
    let version_end = editor[footer + 1..].iter().position(|&b| b == 0).unwrap();
    let platform = footer + 2 + version_end;
    editor[platform..platform + 4].copy_from_slice(&(-2i32).to_le_bytes());
    storage
        .overrides
        .lock()
        .unwrap()
        .insert(main_path.into(), editor);
    let error = prepare(config.clone(), storage.clone(), Cancellation::default())
        .err()
        .context("Editor-format negative")?;
    assert!(format!("{error:#}").contains("target platform -2"));
    storage.overrides.lock().unwrap().clear();

    let dll_path = "Fixture_Data/Managed/UnityEngine.dll";
    let mut engine = fs::read(root.join(dll_path))?;
    let rel = std::str::from_utf8(&main_bytes[footer + 1..platform - 1])?;
    let mvid = match rel {
        "3.0.0f5" => [
            0xbd, 0x07, 0x22, 0xce, 0x93, 0x26, 0x7f, 0x4b, 0xa7, 0x05, 0x62, 0xb2, 0x65, 0x1d,
            0x02, 0xfd,
        ],
        "3.1.0f4" => [
            0x42, 0x4b, 0xd5, 0xa7, 0xdf, 0xc0, 0x65, 0x41, 0xbe, 0x50, 0xf7, 0xf7, 0x64, 0x76,
            0xc2, 0x74,
        ],
        _ => bail!("unexpected version {rel}"),
    };
    let offset = engine
        .windows(16)
        .position(|bytes| bytes == mvid)
        .context("original MVID literal")?;
    engine[offset] ^= 1;
    storage
        .overrides
        .lock()
        .unwrap()
        .insert(dll_path.into(), engine);
    let error = prepare(config.clone(), storage.clone(), Cancellation::default())
        .err()
        .context("wrong-module negative")?;
    assert!(
        format!("{error:#}").contains("original Win32 UnityEngine module"),
        "{error:#}"
    );
    storage.overrides.lock().unwrap().clear();

    storage.overrides.lock().unwrap().insert(
        "Fixture_Data/level0".into(),
        fs::read(root.join("Fixture_Data/wrongLevel"))?,
    );
    let mut live = Live::start(prepare(config, storage, Cancellation::default())?, 0)?;
    let session = live.session.as_mut().context("native")?;
    let mut vm = live.domain.lock()?;
    session.engine.input()?.receive(
        InputFrame {
            buttons_pressed: buttons::SPACE,
            buttons_down: buttons::SPACE,
            ..Default::default()
        },
        240.,
    );
    session.update(&mut vm, 16)?;
    let error = session
        .update(&mut vm, 32)
        .err()
        .context("wrong-release scene negative")?;
    assert!(
        error.to_string().contains("scene release mismatch"),
        "{error}"
    );
    let frame = render::frame(&session.engine, &mut vm)?;
    assert_eq!(
        frame.clears,
        vec![(0, [0., 0., 320., 240.], [0, 0, 255, 255])]
    );
    eprintln!(
        "{rel}: Editor platform, altered UnityEngine MVID and mismatched level0 rejected; scene A stays live"
    );
    Ok(())
}

#[test]
#[ignore = "generate the extended fixture and set UNITY_3_FORMAT8_BOOT + UNITY_FORMAT8_RESOURCES_FILENAME for exact original stock resources"]
fn original_compact3_mesh_public_cube() -> Result<()> {
    use crate::native::gfx::MeshData;
    use crysirror_dotnet::clr::Value;
    let (root, config) = fixture()?;
    let storage = Fixture::storage(&root);
    storage.overrides.lock().unwrap().insert(
        "Fixture_Data/Resources/unity default resources".into(),
        fs::read(env::var("UNITY_FORMAT8_RESOURCES_FILENAME")?)?,
    );
    let live = Live::start(prepare(config, storage, Cancellation::default())?, 0)?;
    let session = live.session.as_ref().context("native")?;
    let mut vm = live.domain.lock()?;
    let script = vm
        .assemblies()
        .find(|(_, a)| a.name == "FixtureRoot")
        .map(|(id, _)| id)
        .context("script assembly")?;
    let cube = vm
        .invoke_static(script, "HistoricalFixture.First", "StockCube", &[])?
        .context("stock Cube")?;
    let id = session.engine.world()?.id(&cube)?;
    let original: std::sync::Arc<MeshData> = crate::native::bind::mesh::mesh(&session.engine, id)?;
    assert_eq!(original.positions.len(), 24);
    assert_eq!(original.submeshes[0].indices.len(), 36);
    let mesh = crate::player_objects::original_unity3_engine(&vm, &session.engine.unity_version)
        .context("original ABI")?;
    let owner = "UnityEngine.Mesh";
    for (name, count) in [
        ("get_vertices", 24),
        ("get_normals", 24),
        ("get_tangents", 24),
        ("get_uv", 24),
        ("get_uv2", 24),
        ("get_colors", 0),
        ("get_triangles", 36),
    ] {
        let h = vm.find_method(mesh, owner, name, 0)?;
        assert!(vm.has_any_binding(owner, name, 0, false));
        let result = vm
            .invoke(h, std::slice::from_ref(&cube))?
            .context("mesh channel")?;
        assert_eq!(vm.array_values(&result)?.len(), count, "{name}");
    }
    let h = vm.find_method(mesh, owner, "GetTriangles", 1)?;
    let result = vm
        .invoke(h.clone(), &[cube.clone(), Value::I32(0)])?
        .context("mesh triangles")?;
    let managed: Vec<_> = vm
        .array_values(&result)?
        .iter()
        .map(|v| v.as_i32().map(|i| i as u32))
        .collect::<Result<_, _>>()?;
    assert_eq!(managed, original.submeshes[0].indices);
    let result = vm
        .invoke(h, &[cube, Value::I32(-1)])?
        .context("negative GetTriangles")?;
    assert!(vm.array_values(&result)?.is_empty());
    eprintln!(
        "{} original Resources.GetBuiltinResource→Cube→eight managed Mesh readers",
        session.engine.unity_version
    );
    Ok(())
}

#[test]
#[ignore = "set UNITY_3_FORMAT8_BOOT to the authored fixture with --builtins copied from the original Win32 default resources"]
fn original_compact3_scene_emits_stock_cube_geometry() -> Result<()> {
    let (root, config) = fixture()?;
    let authored = Fixture::storage(&root);
    let mut live = Live::start(prepare(config, authored, Cancellation::default())?, 0)?;
    let session = live.session.as_mut().context("native session")?;
    let mut vm = live.domain.lock()?;
    let e = &session.engine;
    let frame = render::frame(e, &mut vm)?;
    assert_eq!(frame.clears[0].2, [0, 0, 255, 255]);
    let entries: Vec<_> = e
        .world()?
        .objects
        .values()
        .filter(|o| o.class == crate::class_id::MESH_RENDERER)
        .map(|o| o.name.clone())
        .collect();
    assert_eq!(entries.len(), 1);
    let file = e.files()?.player_file("library/unity default resources")?;
    let material = e.files()?.decode(crate::native::assets::Source {
        file,
        path_id: 10302,
    })?;
    assert_eq!(material.string("m_Name"), Some("Default-Diffuse"));
    assert_eq!(
        material.pptr("m_Shader"),
        Some(PPtr {
            file_id: 0,
            path_id: 7
        })
    );
    let shader = e
        .files()?
        .decode(crate::native::assets::Source { file, path_id: 7 })?;
    assert_eq!(shader.string("m_Name"), Some("Normal-Diffuse"));
    assert_eq!(shader.string("m_Format8ShaderName"), Some("Diffuse"));
    eprintln!(
        "{}: scene MeshRenderer references real original Cube / Default-Diffuse / Diffuse",
        e.unity_version
    );
    if matches!(e.unity_version.as_str(), UNITY_32 | UNITY_33) {
        assert_stock_cube_upload(session, &mut vm)?;
    }
    Ok(())
}

#[path = "player_legacy3_audio_cursor_tests.rs"]
mod audio_cursor;

#[test]
#[ignore = "set UNITY_EARLY_BOOT to a generated format 5 or 6 Mono harness"]
fn original_early_boot_and_script() -> Result<()> {
    use crysirror_dotnet::clr::Value;
    let dir = PathBuf::from(env::var("UNITY_EARLY_BOOT")?);
    let storage = Fixture::storage(&dir);
    let (data, dll) = if dir.join("Contents").exists() {
        ("Contents/Data", "Contents/Resources/UnityEngine.dll")
    } else {
        ("Early_Data", "Early_Data/Managed/UnityEngine.dll")
    };
    let engine = storage.open_asset(&VfsPath::new(Mount::Asset, dll)?)?;
    let main = storage.open_asset(&VfsPath::new(Mount::Asset, &format!("{data}/mainData"))?)?;
    assert_eq!(probe_historical_standalone(engine, main)?, Some([512, 384]));
    let config = Config {
        data_dir: data.into(),
        canvas: None,
        backend: Backend::Mono,
    };
    let pixels = [253, 12, 70, 255, 1, 19, 155, 100];
    storage.overrides.lock().unwrap().insert(
        "pixels.png".into(),
        crysirror_image::encode_png_pixels(2, 1, &pixels)?,
    );
    let mut live = Live::start(prepare(config, storage, Cancellation::default())?, 0)?;
    let s = live.session.as_mut().context("native")?;
    let mut vm = live.domain.lock()?;
    let id = vm
        .assemblies()
        .find(|(_, a)| a.name == "EarlyCallbacks")
        .context("script assembly")?
        .0;
    let trace = |vm: &mut crysirror_dotnet::clr::Runtime| -> Result<i32> {
        Ok(vm
            .invoke_static(id, "FirstScript", "Snapshot", &[])?
            .context("trace")?
            .as_i32()?)
    };
    assert_eq!(trace(&mut vm)?, 12);
    s.update(&mut vm, 20)?;
    assert_eq!(trace(&mut vm)?, 1234);
    s.update(&mut vm, 40)?;
    assert_eq!(trace(&mut vm)?, 12344);
    let read = |vm: &mut crysirror_dotnet::clr::Runtime, name: &str| -> Result<i32> {
        Ok(vm
            .invoke_static(id, "FirstScript", name, &[])?
            .context("script return")?
            .as_i32()?)
    };
    assert_eq!(
        read(&mut vm, "Platform")?,
        if data == "Contents/Data" { 1 } else { 2 }
    );
    for (now, request, from, to) in [(60, "Next", 0, 1), (80, "Back", 1, 0)] {
        vm.invoke_static(id, "FirstScript", request, &[])?;
        assert_eq!(read(&mut vm, "Current")?, from);
        s.update(&mut vm, now)?;
        assert_eq!(read(&mut vm, "Current")?, to);
        assert_eq!(read(&mut vm, "Loaded")?, to);
        assert_eq!(trace(&mut vm)?, 1234);
        assert!(s.engine.ops.lock().unwrap().0.is_empty());
        let expected = if to == 1 {
            [0, 255, 0, 255]
        } else {
            [0, 0, 255, 255]
        };
        assert_eq!(
            render::frame(&s.engine, &mut vm)?.clears,
            vec![(0, [0., 0., 512., 384.], expected)]
        );
    }
    let engine = vm
        .assemblies()
        .find(|(_, a)| a.name == "UnityEngine")
        .unwrap()
        .0;
    if vm.find_type(engine, "UnityEngine.UnityWebStream").is_ok() {
        for (index, expected) in [(0, 1), (1, 1), (-1, 0), (2, 0)] {
            for (method, value) in [
                ("CanLevelBeLoaded", Value::I32(expected)),
                ("GetProgressForLevel", Value::F32(expected as f32)),
            ] {
                assert_eq!(
                    vm.invoke_static(
                        engine,
                        "UnityEngine.UnityWebStream",
                        method,
                        &[Value::I32(index)]
                    )?,
                    Some(value)
                );
            }
        }
    }
    let other = vm
        .invoke_static(id, "FirstScript", "Begin", &[])?
        .context("Coroutine")?;
    assert_eq!(read(&mut vm, "Ticks")?, 0);
    if s.engine.unity_version.starts_with("1.") {
        let wrapper = other.as_object()?;
        assert_ne!(vm.get_field(wrapper, "ptr")?, Value::NativeInt(0));
        vm.invoke_static(
            engine,
            "UnityEngine.Coroutine",
            "Internal_ReleaseCoroutine",
            &[other],
        )?;
        assert_eq!(vm.get_field(wrapper, "ptr")?, Value::NativeInt(0));
    }
    s.update(&mut vm, 100)?;
    assert_eq!(read(&mut vm, "Ticks")?, 1);
    assert!(s.engine.schedule()?.coroutines.is_empty());
    if s.engine.unity_version.starts_with("1.") {
        let www = "UnityEngine.WWW";
        let input = Value::Object(vm.string("a+b c/%/日")?);
        let encoded = vm
            .invoke_static(engine, www, "EscapeURL", &[input])?
            .unwrap();
        assert_eq!(
            crate::native::text(&vm, &encoded)?,
            "a%2bb+c%2f%25%2f%e6%97%a5"
        );
        let decoded = vm
            .invoke_static(engine, www, "UnEscapeURL", &[encoded])?
            .unwrap();
        assert_eq!(crate::native::text(&vm, &decoded)?, "a+b c/%/日");
        let ty = vm.find_type(engine, www)?;
        let obj = vm.new_object(&ty)?;
        let _request = vm.root(obj)?;
        let url = Value::Object(vm.string("file:///C:/game/pixels.png")?);
        let ctor = vm.find_method(engine, www, ".ctor", 1)?;
        let request = Value::Object(obj);
        vm.invoke(ctor, &[request.clone(), url])?;
        let done = vm.find_method(engine, www, "get_isDone", 0)?;
        let pool = crysirror_tasks::TaskPool::new("early-www", 1, 1)?;
        let start = std::time::Instant::now();
        while vm
            .invoke(done.clone(), std::slice::from_ref(&request))?
            .unwrap()
            .as_i32()?
            == 0
        {
            crate::native::bind::web::poll(
                &s.engine,
                &mut vm,
                &mut |_| panic!("unexpected HTTP"),
                &pool,
            )?;
            ensure!(start.elapsed().as_secs() < 4, "WWW timer");
            std::thread::yield_now();
        }
        let get = vm.find_method(engine, www, "get_texture", 0)?;
        let tex = vm
            .invoke(get, std::slice::from_ref(&request))?
            .context("texture")?;
        let tid = s.engine.world()?.id(&tex)?;
        let ty = vm.runtime_type(&tex)?;
        assert_eq!(
            vm.type_name(&ty)?,
            if s.engine.unity_version == "1.2.2" {
                "UnityEngine.FileTexture"
            } else {
                "UnityEngine.Texture2D"
            }
        );
        let www_ty = vm.find_type(engine, www)?;
        let load = vm.find_method_by_signature(&www_ty, "LoadImageIntoTexture", &[ty])?;
        let rev = s.engine.gfx()?.textures[&tid].revision;
        vm.invoke(load, &[request, tex])?;
        let g = s.engine.gfx()?;
        let image = &g.textures[&tid];
        assert_ne!(image.revision, rev);
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(&image.rgba[..], &pixels);
    }
    drop(vm);
    // A missing script cannot become an apparently successful empty scene.
    let broken = Fixture::storage(&dir);
    let name = format!("{data}/mainData");
    let mut data_bytes = fs::read(dir.join(&name))?;
    let index = data_bytes.windows(6).rposition(|w| w == b"CSharp").unwrap();
    data_bytes[index..index + 6].copy_from_slice(b"Absent");
    broken.overrides.lock().unwrap().insert(name, data_bytes);
    let bad = Config {
        data_dir: data.into(),
        canvas: None,
        backend: Backend::Mono,
    };
    let result = Live::start(prepare(bad, broken, Cancellation::default())?, 0);
    let err = result.err().context("missing script accepted")?;
    assert!(format!("{err:#}").contains("Absent!FirstScript"), "{err:#}");
    Ok(())
}

#[test]
#[ignore = "set UNITY_EARLY_APP to an original .app for metadata inspection only"]
fn original_early_mac_managers() -> Result<()> {
    let app = PathBuf::from(env::var("UNITY_EARLY_APP")?);
    let storage = Fixture::storage(&app);
    let read = |name: &str| storage.open_asset(&VfsPath::new(Mount::Asset, name)?);
    let engine = read("Contents/Resources/UnityEngine.dll")?;
    let main = read("Contents/Data/mainData")?;
    assert_eq!(
        probe_historical_standalone(engine, main.clone())?,
        Some([1024, 768])
    );
    let config = Config {
        data_dir: "Contents/Data".into(),
        canvas: None,
        backend: Backend::Mono,
    };
    let file = SerializedFile::open(main)?;
    let loaded = super::super::legacy12::prepare(
        &config,
        storage.as_ref(),
        &Cancellation::default(),
        &file,
    )?;
    assert_eq!(loaded.identity.unity_version, "1.6.1");
    assert_eq!(loaded.scenes.len(), 70);
    assert_eq!(loaded.scenes[0], "Assets/Levels/gameloader.unity");
    assert!(
        loaded
            .vm
            .assemblies()
            .any(|(_, a)| loaded.aliases.get("CSharp") == Some(&a.name))
    );
    Ok(())
}
