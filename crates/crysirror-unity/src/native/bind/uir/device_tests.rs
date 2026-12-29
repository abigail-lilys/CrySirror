// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{bind, gfx::TexEnv, session};
use glam::{Vec2, Vec4};
use std::{fs, path::PathBuf};

#[test]
fn staged_writes_honor_fences_and_batch_limits() -> anyhow::Result<()> {
    let e = session::empty_engine_for_target("2019.1.15f1", [64, 64], Some(5));
    let mut vm = Runtime::with_game_config(Default::default());
    let ranges = vm.allocate_domain_storage(32, 16)?;
    let source = vm.allocate_domain_storage(8, 16)?;
    let desc = |offset: u32, p: usize| {
        [
            offset.to_le_bytes().as_slice(),
            &4u32.to_le_bytes(),
            &(p as u64).to_le_bytes(),
        ]
        .concat()
    };
    vm.write_native(ranges, &[desc(0, source), desc(4, source + 4)].concat())?;
    let args = |limit: i32| {
        [
            Value::NativeInt(1),
            Value::NativeInt(ranges as isize),
            Value::I32(2),
            Value::I32(2),
            Value::I32(limit),
        ]
    };
    uir(&e)?.buffers.insert(1, Arc::new(vec![0u8; 16]));
    vm.write_native(source, &[10; 8])?;
    assert!(device::update(&e, &mut vm, &args(9)).is_err());
    assert!(device::update(&e, &mut vm, &args(17)).is_err());
    let a = uir(&e)?.queue.insert();
    assert!(uir(&e)?.queue.passed(a));
    device::update(&e, &mut vm, &args(10))?;
    let b = uir(&e)?.queue.insert();
    vm.write_native(source, &[20; 8])?;
    device::update(&e, &mut vm, &args(10))?;
    let c = uir(&e)?.queue.insert();
    vm.release_domain_storage(ranges)?;
    vm.release_domain_storage(source)?;
    let mut state = uir(&e)?;
    assert!(!state.queue.passed(b));
    state.wait(b)?;
    assert_eq!(&state.buffers[&1][2..10], &[10; 8]);
    assert!(state.queue.passed(b));
    assert!(!state.queue.passed(c));
    state.sync()?;
    assert_eq!(&state.buffers[&1][2..10], &[20; 8]);
    assert_eq!(state.buffers[&1][10], 0);
    assert!(state.queue.passed(c));
    assert!(state.wait(c + 1).is_err());
    Ok(())
}

#[test]
#[ignore = "requires matching Windows 2019.1/2 modules and tools/UIR2019.cs"]
fn managed_early_uir_pipeline() -> anyhow::Result<()> {
    let dir = PathBuf::from(std::env::var("UNITY_MODULES_2019")?);
    let version = std::env::var("UNITY_TEST_VERSION")?;
    let mut vm = Runtime::with_game_config(Default::default());
    for name in [
        "UnityEngine.SharedInternalsModule",
        "UnityEngine.CoreModule",
        "UnityEngine.UIElementsModule",
    ] {
        vm.load_assembly(&fs::read(dir.join(format!("{name}.dll")))?)?;
    }
    let asm = vm.load_assembly(&fs::read(std::env::var("UNITY_UIR_HARNESS")?)?)?;
    let e = session::empty_engine_for_target(&version, [128, 100], Some(5));
    bind::install(&mut vm, &e);
    let call = |vm: &mut Runtime, name: &str| vm.invoke_static(asm, "UIR2019", name, &[]);
    call(&mut vm, "Subscribe")?;
    repaint_overlays(&e, &mut vm)?;
    assert_eq!(call(&mut vm, "Events")?, Some(Value::I32(1)));
    flush_on_quit(&e, &mut vm)?;
    assert_eq!(call(&mut vm, "Events")?, Some(Value::I32(101)));
    // Simulated host notifications, not a physical GPU reset. The
    // original Utility receiver must route both bool values in order.
    for value in [0, 1] {
        legacy_event(
            &e,
            &mut vm,
            "RaiseGraphicsResourcesRecreate",
            &[Value::I32(value)],
        )?;
    }
    assert_eq!(call(&mut vm, "Resets")?, Some(Value::I32(12)));
    call(&mut vm, "Unsubscribe")?;
    legacy_event(
        &e,
        &mut vm,
        "RaiseGraphicsResourcesRecreate",
        &[Value::I32(0)],
    )?;
    assert_eq!(call(&mut vm, "Resets")?, Some(Value::I32(12)));
    repaint_overlays(&e, &mut vm)?;
    flush_on_quit(&e, &mut vm)?;
    assert_eq!(call(&mut vm, "Events")?, Some(Value::I32(101)));

    let ty = e.managed_type(&vm, "UnityEngine.Material")?;
    let mat = vm.new_object(&ty)?;
    let id = bind::material::new_asset(
        &e,
        &mut vm,
        mat,
        bind::material::CLASS_MATERIAL,
        "UIR test",
        Default::default(),
    )?;
    let mut material = MaterialData::default();
    for (name, texture) in [("_FontTex", 101), ("_MainTex", 102), ("_CustomTex", 103)] {
        material.textures.insert(
            name.into(),
            TexEnv {
                texture: Some(texture),
                ..Default::default()
            },
        );
    }
    e.gfx()?.materials.insert(id, Arc::new(material));
    e.gfx()?.gl.viewport = [11., 7., 64., 40.];
    let draw =
        |vm: &mut Runtime, transform, flags, clipped, expected: [f32; 4]| -> anyhow::Result<()> {
            let params = [
                Value::Object(mat),
                Value::I32(transform),
                Value::I32(flags),
                Value::I32(clipped),
            ];
            let fence = vm
                .invoke_static(asm, "UIR2019", "Draw", &params)?
                .unwrap()
                .as_i32()? as u32;
            assert!(uir(&e)?.queue.passed(fence));
            assert!(uir(&e)?.buffers.is_empty());
            assert!(uir(&e)?.scissor.is_none());
            let parts = parts(&e, Vec2::new(128., 100.))?;
            assert_eq!(parts.len(), 1);
            assert_eq!(parts[0].texture, (flags != 0).then_some(100 + flags));
            let part = &parts[0].part;
            if flags == 0 && expected[0] > 11. {
                verify_pixels(&version, part, expected)?;
            }
            assert!(part.vertices.len() >= 3);
            assert_eq!(part.indices.len(), part.vertices.len());
            let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
            for v in &part.vertices {
                let [x, y, ..] = v.position;
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x),
                    bounds[3].max(y),
                ];
                assert!((v.color[1] - 128. / 255.).abs() < 0.0001);
                assert!((v.uv[0] - (x - 11. - 16. * transform as f32) / 32.).abs() < 0.0001);
            }
            assert!(
                Vec4::from(bounds).abs_diff_eq(Vec4::from(expected), 0.001),
                "{bounds:?} expected {expected:?}"
            );
            Ok(())
        };
    draw(&mut vm, 0, 0, 0, [11., 53., 43., 93.])?;
    draw(&mut vm, 1, 1, 0, [27., 53., 59., 93.])?;
    draw(&mut vm, 1, 2, 1, [35., 80., 47., 88.])?;
    draw(&mut vm, 1, 3, 0, [27., 53., 59., 93.])?;
    if e.since(2019, 2) {
        bind::material::update_material(&e, &mut vm, id, |m| {
            m.colors
                .insert("_PixelClipRect".into(), Vec4::new(28., 2., 64., 40.));
        })?;
        draw(&mut vm, 1, 0, 1, [39., 80., 47., 88.])?;
    } else {
        let buffer = bind::compute::new_buffer(&e, &mut vm, 2, 48, 0)?;
        let (ptr, _) = bind::compute::batch_range(&e, buffer as u32, 0, 0)?;
        // Stored in world, view and pre-transform local space.
        let boxes = [-1f32, -1., 1., 1., -0.25, -1., 1., 1., -1., -1., -0.5, 1.];
        let bytes: Vec<_> = boxes.into_iter().flat_map(f32::to_le_bytes).collect();
        vm.write_native(ptr + 48, &bytes)?;
        e.gfx()?
            .material_buffers
            .insert((id, "_ClippingBuffer".into()), buffer);
        draw(&mut vm, 1, 0, 0, [35., 63., 43., 93.])?;
    }
    Ok(())
}

// A real offscreen compositor pass over the *managed* UIR output. The
// script project only submits the exact part returned by parts().
fn verify_pixels(
    version: &str,
    part: &crysirror_scene::projected_mesh::Part,
    bounds: [f32; 4],
) -> anyhow::Result<()> {
    use std::{
        process::Command,
        time::{SystemTime, UNIX_EPOCH},
    };
    let Some(bin) = std::env::var_os("CRYSIRROR_UNITY_TEST_PLAYER") else {
        return Ok(());
    };
    let root = std::env::temp_dir().join(format!(
        "crysirror-uir-{version}-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    ));
    fs::create_dir_all(root.join("assets"))?;
    let project = serde_json::json!({
        "schema":2, "name":"UIR viewport", "content_revision":"uir-1",
        "canvas":[128,100], "assets":"assets","background":[0,0,255,255],
        "clients":[{"name":"game","adapter":"crysirror-script-v1","game":"static",
            "systems":{"layers":[
                {"id":1,"order":[0,0],"rect":[0,0,128,100],"paint":{"kind":"solid","color":[0,0,255,255]}},
                {"id":2,"order":[0,1],"rect":[0,0,128,100],"paint":{
                    "kind":"projected_mesh","frame":{"size":[128,100],"parts":[part]}
                }}
            ]}}]
    });
    let spec = root.join("project.json");
    let frame = root.join("frame.png");
    fs::write(&spec, serde_json::to_vec(&project)?)?;
    let out = Command::new(bin)
        .arg("render")
        .arg(spec)
        .arg("--output")
        .arg(&frame)
        .args(["--frames", "3", "--data-dir"])
        .arg(root.join("data"))
        .output()?;
    anyhow::ensure!(
        out.status.success(),
        "UIR render failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let image = crysirror_image::decode_standard(&fs::read(&frame)?)?;
    assert_eq!((image.width, image.height), (128, 100));
    let [x, y, right, bottom] = bounds.map(|p| p as usize);
    let pixel = |x: usize, y: usize| {
        let i = (128 * y + x) * 4;
        &image.rgba[i..i + 4]
    };
    // Both clipped shapes include the lower left corner.
    assert!(pixel(x + 1, bottom - 2)[0] > 240 && pixel(x + 1, bottom - 2)[2] < 140);
    for p in [
        pixel(x - 1, bottom - 2),
        pixel(right, bottom - 2),
        pixel(x + 1, y - 1),
        pixel(x + 1, bottom),
    ] {
        assert_eq!(p, &[0, 0, 255, 255]);
    }
    eprintln!("UIR GPU {}", frame.display());
    Ok(())
}
