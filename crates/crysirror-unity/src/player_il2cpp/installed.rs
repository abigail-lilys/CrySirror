// SPDX-License-Identifier: MPL-2.0
//! Shared opt-in tests against the installed Win64 player's metadata and ABI.
//! The harness does not load a scene or open a save.
use super::{GuestBridge, Machine, Rc, Runtime, RuntimeConfig, engine_calls::Coverage, metadata};
use crysirror_guest_x64::{Files, Res, Stat, il2cpp::Il2Cpp};
use std::{path::PathBuf, sync::Arc};

struct Data(PathBuf);
impl Data {
    fn path(&self, path: &str) -> Option<PathBuf> {
        let p = self.0.join(path).canonicalize().ok()?;
        p.starts_with(&self.0).then_some(p)
    }
}
impl Files for Data {
    fn read(&self, path: &str) -> Option<Arc<Vec<u8>>> {
        std::fs::read(self.path(path)?).ok().map(Arc::new)
    }
    fn stat(&self, path: &str) -> Option<Stat> {
        let meta = std::fs::metadata(self.path(path)?).ok()?;
        Some(if meta.is_dir() {
            Stat::Directory
        } else {
            Stat::File(meta.len())
        })
    }
}

pub(super) fn boot() -> Res<(Runtime, Rc<GuestBridge>, Coverage)> {
    boot_with_services(None)
}

// Keep the bare engine audit distinct from the effective player bindings.
// The test engine's storage is empty and read-only. Its build list is supplied
// by the fixture and never loaded as a scene.
pub(super) fn boot_with_services(levels: Option<Vec<String>>) -> Res<(Runtime, Rc<GuestBridge>, Coverage)> {
    let root = PathBuf::from(std::env::var_os("CRYSIRROR_IL2CPP_GAME").unwrap())
        .canonicalize()
        .unwrap();
    let version = std::env::var("UNITY_FRAMEWORK_VERSION").unwrap();
    let data = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .find(|s| s.ends_with("_Data"))
        .unwrap();
    let image = std::fs::read(root.join("GameAssembly.dll")).unwrap();
    let mut m = Machine::new(Box::new(Data(root)), true)?;
    m.load(&image, "GameAssembly.dll")?;
    let g = Arc::new(Il2Cpp::start(&mut m, &data)?);
    let mut vm = Runtime::with_game_config(RuntimeConfig::default());
    let mut limits = crysirror_dotnet::clr::ResourceLimits::default();
    limits.max_loaded_assemblies = Some(1024);
    limits.max_metadata_bytes = Some(512 << 20);
    vm.set_resource_limits(limits).unwrap();
    let metadata = metadata::populate(&mut m, &g, &mut vm)?;
    let e = crate::native::session::empty_engine_for_target(&version, [640, 360], Some(19));
    let player = levels.is_some();
    if let Some(levels) = levels {
        crate::player_bindings::install_platform(&mut vm, 19);
        crate::player_prefs::install(&mut vm, e.storage.clone(), "fixture", "abi")
            .map_err(|e| crysirror_guest_x64::Stop::Error(e.to_string()))?;
        crate::player_paths::install(&mut vm, &data, e.storage.clone());
        crate::burst::install(&mut vm);
        crate::scene_utility::install(&mut vm, levels);
    }
    crate::native::bind::install(&mut vm, &e);
    let (bridge, coverage) = GuestBridge::new(m, g.clone(), e, metadata, &mut vm, &image)?;
    if player {
        super::install_host_overrides(&bridge, &data, &version)?;
        super::burst::install(&bridge)?;
    }
    Ok((vm, bridge, coverage))
}

#[test]
#[ignore = "requires a Win64 IL2CPP player with RG.Settings.SceneSettings.SceneDictionary"]
fn original_guest_inherited_list_parameters() -> Res<()> {
    let (mut vm, bridge, _) = boot()?;
    let dictionary = &bridge.metadata.class_to_type[
        &bridge.metadata.name_to_class["RG.Settings.SceneSettings+SceneDictionary"]
    ];
    let value = &bridge.metadata.class_to_type[
        &bridge.metadata.name_to_class["RG.Settings.SceneSettings+SceneParameter"]
    ];
    let fields = vm.instance_fields(dictionary).unwrap();
    for (name, elem) in [("_keyData", vm.builtin("System.Int32")), ("_valueData", value.clone())] {
        let field = fields.iter().find(|f| {
            vm.assembly(f.assembly).unwrap().field(f.token).unwrap().name == name
        }).unwrap();
        let ty = vm.field_type(field).unwrap();
        let mut expected = vm.builtin("System.Collections.Generic.List`1");
        expected.generic_args = vec![elem].into();
        assert_eq!(ty, expected, "{name}");
    }
    Ok(())
}

#[test]
#[ignore = "requires a Win64 IL2CPP player with SimpleAnimationPlayable"]
fn original_guest_constructed_playable_type() -> Res<()> {
    let (mut vm, bridge, _) = boot()?;
    let map = &bridge.metadata;
    let mut m = bridge.machine.borrow_mut();
    let g = &bridge.guest;
    let open = map.name_to_class["UnityEngine.Playables.ScriptPlayable`1"];
    let argument = map.name_to_class["SimpleAnimationPlayable"];
    let mut ty = map.class_to_type[&open].clone();
    ty.generic_args = vec![map.class_to_type[&argument].clone()].into();
    let closed = map.class_for_type(&vm, g, &mut m, &ty)?.unwrap();
    assert_ne!(closed, open);
    let args = g.generic_arguments(&mut m, closed)?.unwrap();
    assert_eq!(args.len(), 1);
    assert_eq!(g.class_from_type(&mut m, args[0])?, argument);
    assert_eq!(map.class_for_type(&vm, g, &mut m, &ty)?, Some(closed));
    assert_eq!(map.type_for_class(&mut vm, g, &mut m, closed)?, Some(ty));
    Ok(())
}
