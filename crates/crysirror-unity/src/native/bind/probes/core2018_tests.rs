// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::{
    managed::{Fields, Value as F},
    native::{bind, session},
};
use crysirror_core::{
    Error, Result as HostResult, path::VfsPath, service::FileSystem, state::Command,
};

#[derive(Default)]
struct Capture(Vec<serde_json::Value>);
impl FileSystem for Capture {
    fn read(&mut self, _: ClientId, _: &VfsPath) -> HostResult<Vec<u8>> {
        Err(Error::NotFound)
    }
    fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> HostResult<()> {
        Err(Error::ReadOnly)
    }
}
impl HostServices for Capture {
    fn now_ms(&self) -> u64 {
        0
    }
    fn submit(&mut self, _: ClientId, _: &[Command]) -> HostResult<()> {
        unreachable!()
    }
    fn submit_engine(&mut self, _: ClientId, schema: u32, data: &[u8]) -> HostResult<()> {
        assert_eq!(schema, 1);
        self.0.push(serde_json::from_slice(data).unwrap());
        Ok(())
    }
}

#[test]
#[ignore = "requires original 2018.1.9f2 CoreModule"]
fn original_2018_core_queue_tiers_and_probe_publication() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_MODULES_2018_1")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let core = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target("2018.1.9f2", [640, 480], Some(19));
    bind::install(&mut vm, &e);
    let layer = vm
        .invoke_static(core, "UnityEngine.Camera", "get_PreviewCullingLayer", &[])?
        .unwrap()
        .as_i32()?;
    assert_eq!(1u32.checked_shl(layer as u32), Some(0x80000000));
    assert_eq!(
        vm.invoke_static(
            core,
            "UnityEngine.DrivenRectTransformTracker",
            "CanRecordModifications",
            &[]
        )?,
        Some(Value::I32(1))
    );
    const QUEUE: &str = "UnityEngine.UnityEventQueueSystem";
    let address = vm.invoke_static(core, QUEUE, "GetGlobalEventQueue", &[])?;
    assert!(matches!(address, Some(Value::NativeInt(p)) if p != 0));
    assert_eq!(
        vm.invoke_static(core, QUEUE, "GetGlobalEventQueue", &[])?,
        address
    );
    const SETTINGS: &str = "UnityEngine.Rendering.GraphicsSettings";
    bind::auto::store(
        &e,
        SETTINGS,
        None,
        "m_ShaderDefinesPerShaderCompiler",
        F::Array(vec![F::Struct(Fields(vec![
            ("shaderPlatform".into(), F::Int(4)),
            ("defines_Tier1".into(), F::Array(vec![F::Int(2)])),
            ("defines_Tier2".into(), F::Array(vec![F::Int(4)])),
        ]))]),
    )?;
    for (tier, bit, want) in [(0, 1, 1), (1, 1, 0), (1, 2, 1), (0, 2, 0)] {
        assert_eq!(
            vm.invoke_static(
                core,
                SETTINGS,
                "HasShaderDefine",
                &[Value::I32(tier), Value::I32(bit)]
            )?,
            Some(Value::I32(want))
        );
    }
    let scene = e.world()?.new_scene("Probe", "Probe.unity", 0);
    e.world()?.active_scene = scene;
    let go = bind::core::create_game_object(&e, &mut vm, None, "Probe", false)?;
    let ty = vm.find_type(core, OWNER)?;
    let id = bind::core::add_component(&e, &mut vm, go, &ty)?;
    let wrapper = e.world()?.wrapper(id)?;
    let request = vm.find_method(core, OWNER, "RenderProbe", 0)?;
    let done = vm.find_method(core, OWNER, "IsFinishedRendering", 1)?;
    let mut host = Capture::default();
    for step in 1..=2 {
        let ticket = vm
            .invoke(request.clone(), std::slice::from_ref(&wrapper))?
            .unwrap();
        assert_eq!(ticket, Value::I32(step));
        let args = [wrapper.clone(), ticket];
        assert_eq!(vm.invoke(done.clone(), &args)?, Some(Value::I32(0)));
        present(&e, &mut host, ClientId(1))?;
        assert_eq!(vm.invoke(done.clone(), &args)?, Some(Value::I32(1)));
    }
    assert_eq!(host.0.len(), 2);
    assert_eq!(
        host.0[0]["world"][0]["entity"]["reflection_probe"]["revision"],
        1
    );
    assert_eq!(host.0[1]["world"][0]["probe"]["revision"], 2);

    let rt_type = vm.find_type(core, "UnityEngine.RenderTexture")?;
    let rt = vm.new_object(&rt_type)?;
    let mut fields = bind::rendertexture::defaults(8, 8);
    props::set_field(&mut fields, "m_Dimension", F::Int(3));
    props::set_field(&mut fields, "m_Flags", F::Int(3));
    let target = bind::material::new_asset(&e, &mut vm, rt, 84, "Cube", fields)?;
    let cam_ty = vm.find_type(core, "UnityEngine.Camera")?;
    let cam = bind::core::add_component(&e, &mut vm, go, &cam_ty)?;
    let set_color = |source, rgba: Vec<f32>| {
        props::update_fields(&e, source, |f| {
            props::set_field(f, "m_ClearFlags", F::Int(2));
            props::set_field(f, "m_BackGroundColor", F::Floats(rgba));
        })
    };
    let camera = e.world()?.wrapper(cam)?;
    let op = vm.find_method(core, "UnityEngine.Camera", "RenderToCubemap", 3)?;
    for (mask, color) in [(63, vec![1., 0., 0., 1.]), (18, vec![0., 1., 0., 1.])] {
        set_color(cam, color)?;
        assert_eq!(
            vm.invoke(
                op.clone(),
                &[
                    camera.clone(),
                    Value::Object(rt),
                    Value::I32(mask),
                    Value::I32(2)
                ]
            )?,
            Some(Value::I32(1))
        );
    }
    for level in 0..=3 {
        let ([w, h, z], rgba) = e.gfx()?.volumes[&target].published_level(level).unwrap();
        assert_eq!([w, h, z], [8 >> level, 8 >> level, 6]);
        for (i, face) in rgba.chunks_exact(w * h).enumerate() {
            let want = if i == 1 || i == 4 {
                [0, 255, 0, 255]
            } else {
                [255, 0, 0, 255]
            };
            assert!(face.iter().all(|p| *p == want), "face {i} mip {level}");
        }
    }
    set_color(id, vec![0., 0., 1., 1.])?;
    let explicit = vm.find_method(core, OWNER, "RenderProbe", 1)?;
    let ticket = vm
        .invoke(explicit, &[wrapper.clone(), Value::Object(rt)])?
        .unwrap();
    assert_eq!(vm.invoke(done, &[wrapper, ticket])?, Some(Value::I32(1)));
    let (_, rgba) = e.gfx()?.volumes[&target].published_level(0).unwrap();
    assert!(rgba.iter().all(|p| *p == [0, 0, 255, 255]));
    present(&e, &mut host, ClientId(1))?;
    assert_eq!(host.0.len(), 2);
    Ok(())
}
