// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};
use anyhow::{Context, Result};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

struct Response(Vec<u8>);
impl HttpRequestJob for Response {
    fn client(&self) -> crysirror_core::state::ClientId {
        crysirror_core::state::ClientId(1)
    }
    fn poll(&mut self) -> crysirror_core::Result<HttpRequestState> {
        Ok(HttpRequestState::Ready(HttpResponse {
            status: 200,
            headers: vec![],
            body: std::mem::take(&mut self.0),
        }))
    }
}

#[test]
#[ignore = "original Unity managed modules and a local unmodified AssetBundle"]
fn original_download_handler_defers_publication_and_tracks_transfer() -> Result<()> {
    let dir = PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let version = std::env::var("UNITY_FRAMEWORK_VERSION")?;
    let bundle = fs::read(std::env::var("UNITY_QA_BUNDLE")?)?;
    for (auto, valid) in [(false, true), (true, true), (false, false)] {
        let mut vm = Runtime::with_game_config(Default::default());
        for module in [
            "ManagedKernel",
            "Scripting",
            "Core",
            "UnityWebRequest",
            "AssetBundle",
            "UnityWebRequestAssetBundle",
        ] {
            let file = dir.join(format!("UnityEngine.{module}Module.dll"));
            if file.exists() {
                vm.load_assembly(&fs::read(file)?)?;
            }
        }
        let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
        bind::install(&mut vm, &e);
        let dh = e.managed_type(&vm, "UnityEngine.Networking.DownloadHandlerAssetBundle")?;
        let auto_get = vm.find_method_by_signature(&dh, "get_autoLoadAssetBundle", &[])?;
        let auto_set = vm.find_method_by_signature(
            &dh,
            "set_autoLoadAssetBundle",
            &[TypeHandle::builtin(2)],
        )?;
        let transferred = vm.find_method_by_signature(&dh, "get_isDownloadComplete", &[])?;
        let asset = vm.find_method_by_signature(&dh, "get_assetBundle", &[])?;
        let obj = vm.new_object(&dh)?;
        let _root = vm.root(obj)?;
        let this = Value::Object(obj);
        let url = "https://local.invalid/bundle";
        let ctor = vm.find_method_by_signature(
            &dh,
            ".ctor",
            &[TypeHandle::builtin(14), TypeHandle::builtin(9)],
        )?;
        let name = Value::Object(vm.string(url)?);
        vm.invoke(ctor, &[this.clone(), name, Value::I32(0)])?;
        let id = ptr(&mut vm, &this)?;
        let args = std::slice::from_ref(&this);
        assert_eq!(vm.invoke(auto_get.clone(), args)?, Some(Value::I32(0)));
        assert_eq!(vm.invoke(transferred.clone(), args)?, Some(Value::I32(0)));
        vm.invoke(auto_set, &[this.clone(), Value::I32(i32::from(auto))])?;
        assert_eq!(
            vm.invoke(auto_get, args)?,
            Some(Value::I32(i32::from(auto)))
        );
        let bytes = if valid {
            bundle.clone()
        } else {
            b"not an archive".to_vec()
        };
        let req = Request {
            url: url.into(),
            download: Some(id),
            phase: Phase::Http(Box::new(Response(bytes))),
            ..Default::default()
        };
        state(&e)?.requests.insert(1, req);
        let pool = TaskPool::new("bundle-test", 1, 1)?;
        let mut begin = |_| panic!("test must not send any network traffic");
        poll(&e, &mut vm, &mut begin, &pool)?;
        assert_eq!(vm.invoke(transferred.clone(), args)?, Some(Value::I32(1)));
        assert!(!state(&e)?.handlers[&id].done);
        assert_eq!(e.bundles()?.live.len(), 0);
        let until = Instant::now() + Duration::from_secs(5);
        while !state(&e)?.handlers[&id].done {
            poll(&e, &mut vm, &mut begin, &pool)?;
            anyhow::ensure!(Instant::now() < until, "bundle did not finish");
            std::thread::yield_now();
        }
        assert_eq!(vm.invoke(transferred, args)?, Some(Value::I32(1)));
        assert_eq!(e.bundles()?.live.len(), usize::from(auto && valid));
        let got = vm.invoke(asset.clone(), args)?.context("bundle getter")?;
        assert_eq!(got.is_null(), !valid);
        assert_eq!(e.bundles()?.live.len(), usize::from(valid));
        assert_eq!(vm.invoke(asset, args)?, Some(got));
        assert_eq!(e.bundles()?.live.len(), usize::from(valid));
        assert_eq!(state(&e)?.requests[&1].error == OK, valid);
    }
    Ok(())
}
