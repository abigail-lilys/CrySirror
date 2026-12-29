// SPDX-License-Identifier: MPL-2.0
//! Unity 5.4 and 2017.4.24f1 Windows player AssetBundleCreateRequest compatibility.
//! A request can bypass stripped type fingerprints before its completion,
//! not the independent archive, CRC or player build-target checks.
use super::{
    Engine, ObjectRef, Operation, R, Runtime, Shared, Value, VfsPath, create_bundle_wrapper, on,
};
use crate::{SerializedFile, TreeRegistry, bundle::Bundle, class_id};
use crysirror_dotnet::clr::Error;

const VERSION: &str = "2017.4.24f1";
const REQUEST: &str = "UnityEngine.AssetBundleCreateRequest";

pub(in crate::native) fn active(e: &Engine) -> bool {
    e.unity_version == VERSION || e.unity_version.starts_with("5.4.")
}

pub(in crate::native) struct Pending(Option<(VfsPath, Bundle)>);

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    if e.unity_version.starts_with("5.4.") {
        // 5.4.6f3 375500/375530 access +0x100 verbatim, even after completion.
        on(
            vm,
            e,
            REQUEST,
            &["get_compatibilityChecks"],
            0,
            false,
            |e, vm, a| {
                let id = id(e, vm, &a[0])?;
                Ok(Some(Value::I32(e.with_op(id, |op| op.bundle_check_mask)?)))
            },
        );
        on(
            vm,
            e,
            REQUEST,
            &["set_compatibilityChecks"],
            1,
            false,
            |e, vm, a| {
                let id = id(e, vm, &a[0])?;
                let flags = a[1].as_i32()?;
                e.with_op(id, |op| {
                    op.bundle_check_mask = flags;
                    // TryToLoadAndInitializeAssetBundle at 1e3f0 tests bit 0
                    // before TestAssetBundleCompatibility, never the full enum.
                    op.skip_bundle_checks = flags & 1 == 0;
                })?;
                Ok(None)
            },
        );
    } else if active(e) {
        // 63C8D0 clears the derived request's check flag, even if its native
        // operation already completed. A late call does not restart it.
        on(
            vm,
            e,
            REQUEST,
            &["DisableCompatibilityChecks"],
            0,
            false,
            |e, vm, a| {
                let id = id(e, vm, &a[0])?;
                e.with_op(id, |op| op.skip_bundle_checks = true)?;
                Ok(None)
            },
        );
    }
}

fn bad_request() -> Error {
    Error::Managed {
        type_name: "System.NullReferenceException".into(),
        message: "GetRef".into(),
        stack_trace: Vec::new(),
    }
}
fn id(e: &Engine, vm: &mut Runtime, this: &Value) -> R<isize> {
    let wrapper = this.as_object().map_err(|_| bad_request())?;
    let ptr = vm.get_field(wrapper, "m_Ptr")?.as_native_int()?;
    if ptr != 0
        && e.with_op(ptr, |op| {
            op.wrapper.as_ref().is_some_and(|w| w.object() == wrapper)
        })
        .unwrap_or(false)
    {
        Ok(ptr)
    } else {
        Err(bad_request())
    }
}

pub(super) fn request(
    e: &Engine,
    vm: &mut Runtime,
    content: Option<(VfsPath, Bundle)>,
) -> R<Option<Value>> {
    let (obj, id) = e.new_operation(
        vm,
        REQUEST,
        Operation {
            legacy_2017_bundle: Some(Pending(content)),
            bundle_check_mask: 3, // 5.4.6f3 AssetBundleLoadFromAsyncOperation ctor 1d590
            ..Operation::default()
        },
    )?;
    e.defer_op(id)?;
    Ok(Some(Value::Object(obj)))
}

pub(in crate::native) fn finish(e: &Engine, vm: &mut Runtime, id: isize) -> R<()> {
    let (pending, skip) = e.with_op(id, |op| {
        (op.legacy_2017_bundle.take(), op.skip_bundle_checks)
    })?;
    let Some(Pending(Some((path, bundle)))) = pending else {
        return Ok(());
    };
    let result = publish(e, vm, &path, bundle, skip)?
        .map(|obj| vm.root(obj))
        .transpose()?;
    e.with_op(id, |op| op.result = result)?;
    Ok(())
}

pub(super) fn get(e: &Engine, vm: &mut Runtime, this: &Value) -> R<Option<Value>> {
    let id = id(e, vm, this)?;
    // The original getter pumps a pending load to completion before reading
    // its result, unlike the host's ordinary AssetBundleRequest getters.
    if !e.with_op(id, |op| op.done)? {
        e.complete_op(vm, id)?;
    }
    Ok(Some(e.with_op(id, |op| {
        op.result
            .as_ref()
            .map_or(Value::Null, |bundle| Value::Object(bundle.object()))
    })?))
}

pub(super) fn publish(
    e: &Engine,
    vm: &mut Runtime,
    path: &VfsPath,
    bundle: Bundle,
    skip_hashes: bool,
) -> R<Option<ObjectRef>> {
    let (player, opened) = {
        let mut files = e.files()?;
        let player = files
            .files
            .iter()
            .find(|f| f.bundle.is_none())
            .map_or(19, |f| f.file.platform);
        let opened =
            files.open_bundle_validated(path, bundle, |r, f| validate(r, f, player, skip_hashes));
        if opened.is_ok()
            && [142, 290]
                .into_iter()
                .any(|id| files.registry.lookup(id, None).is_none())
        {
            for (id, tree) in crate::layouts::for_version(VERSION) {
                if matches!(id, 142 | 290) {
                    files.registry.insert_class(id, tree);
                }
            }
        }
        (player, opened)
    };
    let index = match opened {
        Ok(i) => i,
        Err(err) => {
            e.warn(format!(
                "AssetBundle {} (player target {player}): {err:#}",
                path.relative()
            ));
            return Ok(None);
        }
    };
    match create_bundle_wrapper(e, vm, path, index) {
        Ok(obj) => Ok(Some(obj)),
        Err(err) => {
            e.files()?.unload_bundle(index);
            e.warn(format!("AssetBundle {}: {err}", path.relative()));
            Ok(None)
        }
    }
}

fn validate(
    registry: &TreeRegistry,
    file: &SerializedFile,
    player: i32,
    skip_hashes: bool,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        player == file.platform || matches!((player, file.platform), (5, 19) | (19, 5)),
        "file built for another build target ({})",
        file.platform,
    );
    if skip_hashes {
        return Ok(());
    }
    // 2EC9D0 succeeds immediately for SerializeTypeTrees on. The player
    // validator enumerates types, including ones not referenced by objects.
    for t in &file.types {
        if t.tree.is_some() || ignored_class(t.class_id) {
            continue;
        }
        let expected = if t.class_id == class_id::MONO_BEHAVIOUR {
            t.script_id
                .as_ref()
                .map_or([0; 16], |id| registry.player_script_hash(id))
        } else {
            builtin_hash(t.class_id)
        };
        anyhow::ensure!(
            t.type_hash == expected,
            "stripped type {} does not match the player's type fingerprint",
            t.class_id,
        );
    }
    Ok(())
}

fn ignored_class(id: i32) -> bool {
    matches!(id, 241 | 243 | 245 | 1011 | 1012 | 1046 | 1052..=1054) || id < -1
}

fn builtin_hash(id: i32) -> [u8; 16] {
    hashes::WINDOWS_X64
        .binary_search_by_key(&id, |p| p.0)
        .map(|i| hashes::WINDOWS_X64[i].1.to_be_bytes())
        .unwrap_or_default()
}

mod hashes;

#[test]
#[ignore = "Requires installed Unity 2017 CoreModule and same-player AssetBundle oracle"]
fn ec2017_bundle_request_skip_hashes_matches_retail() -> anyhow::Result<()> {
    use crate::native::{bind, session};
    use anyhow::Context;
    use crysirror_core::{path::Mount, service::ClientStorage};
    use std::{env, fs, path::PathBuf, sync::Arc};

    const ASSET_BUNDLE: &str = "UnityEngine.AssetBundle";
    const OP: &str = "UnityEngine.AsyncOperation";

    struct FixtureStorage(PathBuf);
    impl ClientStorage for FixtureStorage {
        fn read(&self, path: &VfsPath) -> crysirror_core::Result<Vec<u8>> {
            let Some(name) = path.relative().strip_prefix("fixture/") else {
                return Err(crysirror_core::Error::NotFound);
            };
            fs::read(self.0.join(name)).map_err(|_| crysirror_core::Error::NotFound)
        }
        fn write_atomic(&self, _: &VfsPath, _: &[u8]) -> crysirror_core::Result<()> {
            Err(crysirror_core::Error::ReadOnly)
        }
        fn remove(&self, _: &VfsPath) -> crysirror_core::Result<()> {
            Err(crysirror_core::Error::ReadOnly)
        }
        fn list(&self, _: Mount, _: &str) -> crysirror_core::Result<Vec<String>> {
            Ok(vec![])
        }
    }

    let md = PathBuf::from(env::var_os("UNITY_MODULES_2017").context("installed EC CoreModule")?);
    let dir =
        PathBuf::from(env::var_os("UNITY_2017_BUNDLE_REQUEST_FIXTURE").context("bundle fixture")?);
    let oracle = fs::read_to_string(
        env::var_os("UNITY_2017_BUNDLE_REQUEST_ORACLE").context("Wine output")?,
    )?;
    let mut vm = Runtime::with_game_config(Default::default());
    vm.load_assembly(&fs::read(md.join("mscorlib.dll"))?)?;
    let module = vm.load_assembly(&fs::read(md.join("UnityEngine.CoreModule.dll"))?)?;
    let mut e = session::empty_engine(VERSION, [640, 480]);
    Arc::get_mut(&mut e).unwrap().storage = Arc::new(FixtureStorage(dir.clone()));
    bind::install(&mut vm, &e);
    let ty = vm.find_type(module, REQUEST)?;
    let raw = Value::Object(vm.new_object(&ty)?);
    let disable = vm.find_method(module, REQUEST, "DisableCompatibilityChecks", 0)?;
    let is_done = vm.find_method(module, OP, "get_isDone", 0)?;
    let getter = vm.find_method(module, REQUEST, "get_assetBundle", 0)?;
    let names = vm.find_method(module, ASSET_BUNDLE, "GetAllAssetNames", 0)?;
    let unload = vm.find_method(module, ASSET_BUNDLE, "Unload", 1)?;
    let err = vm.invoke(disable.clone(), &[raw]).unwrap_err();
    assert!(
        err.to_string().contains("System.NullReferenceException")
            && err.to_string().contains("GetRef"),
        "{err}"
    );
    let cs = |b| if b { "True" } else { "False" };
    let mut rows = 0;
    for tag in [
        "strippedBad",
        "strippedOk",
        "strippedOne",
        "platformA",
        "platformB",
        "platformC",
        "platformD",
        "platformE",
        "platformF",
        "fingerprintTreeBad",
        "test",
        "repacked",
        "invalid",
        "missing",
    ] {
        for (name, before, after) in [
            ("untouched", false, false),
            ("early", true, false),
            ("late", false, true),
            ("memory", true, false),
            ("crc", true, false),
        ] {
            if tag == "missing" && matches!(name, "memory" | "crc") {
                continue;
            }
            let prefix = format!("fixture/{tag}/{name}");
            let request = match name {
                "memory" | "crc" => {
                    let array = Value::Object(vm.new_byte_array(fs::read(dir.join(tag))?)?);
                    let (method, args) = match name {
                        "crc" => ("LoadFromMemoryAsync", vec![array, Value::I32(0x12345678)]),
                        _ => ("LoadFromMemoryAsync", vec![array]),
                    };
                    vm.invoke_static(module, ASSET_BUNDLE, method, &args)?
                }
                _ => {
                    let path = Value::Object(vm.string(&format!("fixture/{tag}"))?);
                    vm.invoke_static(module, ASSET_BUNDLE, "LoadFromFileAsync", &[path])?
                }
            }
            .context("load request")?;
            assert!(!request.is_null(), "{prefix}");
            assert_eq!(
                vm.invoke(is_done.clone(), &[request.clone()])?
                    .unwrap()
                    .as_i32()?,
                0,
                "{prefix}"
            );
            if before {
                vm.invoke(disable.clone(), &[request.clone()])?;
            }
            let bundle = vm
                .invoke(getter.clone(), &[request.clone()])?
                .context("assetBundle")?;
            assert_ne!(
                vm.invoke(is_done.clone(), &[request.clone()])?
                    .unwrap()
                    .as_i32()?,
                0,
                "{prefix}"
            );
            let check = format!(
                "{prefix} isDone-after True hasBundle {}",
                cs(!bundle.is_null())
            );
            assert!(
                oracle.lines().any(|l| l == check),
                "nonmatching original row {check}; warnings: {:?}",
                e.log.lock().unwrap()
            );
            if after {
                vm.invoke(disable.clone(), &[request.clone()])?;
                let again = vm
                    .invoke(getter.clone(), &[request])?
                    .context("assetBundle again")?;
                assert_eq!(
                    bundle, again,
                    "{prefix}: late disable changed a completed result"
                );
            }
            if !bundle.is_null() {
                let assets = vm
                    .invoke(names.clone(), &[bundle.clone()])?
                    .context("GetAllAssetNames")?;
                let entries = vm.array_values(&assets)?;
                let found: anyhow::Result<Vec<_>> = entries
                    .iter()
                    .map(|v| Ok(String::from_utf16(&vm.string_value(v)?)?))
                    .collect();
                let check = format!("{prefix} names {}", found?.join(","));
                assert!(
                    oracle.lines().any(|l| l == check),
                    "nonmatching original row {check}; warnings: {:?}",
                    e.log.lock().unwrap()
                );
                vm.invoke(unload.clone(), &[bundle, Value::I32(1)])?;
            }
            assert!(
                e.bundles()?.live.is_empty(),
                "failure left a published bundle behind: {prefix}"
            );
            rows += 1;
        }
        let path = Value::Object(vm.string(&format!("fixture/{tag}"))?);
        let sync = vm
            .invoke_static(module, ASSET_BUNDLE, "LoadFromFile", &[path])?
            .context("sync result")?;
        let check = format!("fixture/{tag}/sync hasBundle {}", cs(!sync.is_null()));
        assert!(
            oracle.lines().any(|line| line == check),
            "nonmatching original row {check}; warnings: {:?}",
            e.log.lock().unwrap()
        );
        if !sync.is_null() {
            vm.invoke(unload.clone(), &[sync, Value::I32(1)])?;
        }
        rows += 1;
    }
    assert_eq!(rows, 82);
    // The original player computes stable hashes for four present but
    // unregistered class descriptors. The other three excluded legacy class
    // IDs are normalized away by 6212A0. None of these types has an object
    // instance in the fixture. Only test additional fixtures when supplied.
    if oracle.lines().any(|l| l.starts_with("fixture/heap")) {
        let mut extra_rows = 0;
        for id in [362, 1108, 1268269756, 2089858483, 241, 243, 245] {
            for suffix in ["keep", "flip"] {
                for (mode, enable_checks) in [("untouched", true), ("early", false)] {
                    let path = format!("fixture/heap{id}{suffix}");
                    let path_arg = Value::Object(vm.string(&path)?);
                    let request = vm
                        .invoke_static(module, ASSET_BUNDLE, "LoadFromFileAsync", &[path_arg])?
                        .context("heap class request")?;
                    if !enable_checks {
                        vm.invoke(disable.clone(), &[request.clone()])?;
                    }
                    let bundle = vm
                        .invoke(getter.clone(), &[request])?
                        .context("heap class result")?;
                    let check = format!(
                        "{path}/{mode} isDone-after True hasBundle {}",
                        cs(!bundle.is_null())
                    );
                    assert!(
                        oracle.lines().any(|line| line == check),
                        "nonmatching original row {check}"
                    );
                    if !bundle.is_null() {
                        vm.invoke(unload.clone(), &[bundle, Value::I32(1)])?;
                    }
                    extra_rows += 1;
                }
            }
        }
        assert_eq!(extra_rows, 28);
    }
    // On normal frame completion (rather than getter-forced completion) the
    // per-operation flag must still be observed before publication.
    let bad = Value::Object(vm.new_byte_array(fs::read(dir.join("strippedBad"))?)?);
    let request = vm
        .invoke_static(module, ASSET_BUNDLE, "LoadFromMemoryAsync", &[bad])?
        .unwrap();
    vm.invoke(disable, &[request.clone()])?;
    e.complete_deferred(&mut vm)?;
    let result = vm.invoke(getter, &[request])?.context("deferred result")?;
    assert!(!result.is_null());
    Ok(())
}
