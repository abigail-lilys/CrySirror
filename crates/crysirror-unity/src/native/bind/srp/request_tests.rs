// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, session};
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "requires stock Unity 6 Mono modules and CameraRenderRequest.dll"]
fn original_camera_submit_custom_request() -> anyhow::Result<()> {
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    for name in ["SharedInternals", "ManagedKernel", "Scripting", "Core"] {
        let path = dir.join(format!("UnityEngine.{name}Module.dll"));
        if path.exists() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let scripting = dir.join("Unity.Scripting.dll");
    if scripting.exists() {
        vm.load_assembly(&fs::read(scripting)?)?;
    }
    let script = vm.load_assembly(&fs::read(env::var("UNITY_REQUEST_HARNESS")?)?)?;
    let e = session::empty_engine_for_target(
        &env::var("UNITY_FRAMEWORK_VERSION")?,
        [320, 180],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let scene = e.world()?.new_scene("Preview", "Preview.unity", 0);
    e.world()?.scene_mut(scene).unwrap().loaded = true;
    e.world()?.active_scene = scene;
    let result = vm
        .invoke_static(script, "RequestPipeline", "Run", &[])?
        .unwrap();
    assert_eq!(
        result.as_i32()?,
        1,
        "request identity, destination pixels and regular render"
    );
    let gfx = e.gfx()?;
    assert!(!gfx.srp.running && !gfx.srp.active && gfx.srp.alone.is_none());
    Ok(())
}
