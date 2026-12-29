// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::{
    bind,
    gfx::{MeshData, SubMesh},
    session,
};
use glam::Vec3;
use std::{env, fs, path::PathBuf};

#[test]
#[ignore = "set UNITY_FRAMEWORK_DIR and UNITY_FRAMEWORK_VERSION to a recent Linux Mono Player"]
fn original_command_buffer_mesh_pixels() -> anyhow::Result<()> {
    const CB: &str = "UnityEngine.Rendering.CommandBuffer";
    let version = env::var("UNITY_FRAMEWORK_VERSION")?;
    let dir = PathBuf::from(env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    for module in [
        "UnityEngine.ManagedKernelModule.dll",
        "UnityEngine.ScriptingModule.dll",
    ] {
        let path = dir.join(module);
        if path.exists() {
            vm.load_assembly(&fs::read(path)?)?;
        }
    }
    let e = session::empty_engine_for_target(&version, [320, 180], Some(24));
    bind::install(&mut vm, &e);
    let mut asset = |class, name: &str, ty: &str, fields| -> anyhow::Result<_> {
        let t = vm.find_type(asm, ty)?;
        let obj = vm.new_object(&t)?;
        let id = material::new_asset(&e, &mut vm, obj, class, name, fields)?;
        Ok((id, Value::Object(obj)))
    };
    let (target, _) = asset(
        84,
        "surface",
        "UnityEngine.RenderTexture",
        rendertexture::defaults(32, 32),
    )?;
    let (mid, mesh) = asset(43, "triangle", "UnityEngine.Mesh", Default::default())?;
    let (shader, _) = asset(48, "Unlit/Color", "UnityEngine.Shader", Default::default())?;
    let (ui, _) = asset(48, "UI/Default", "UnityEngine.Shader", Default::default())?;
    let (id, mat) = asset(21, "paint", "UnityEngine.Material", Default::default())?;
    let mut data = MeshData::default();
    data.positions = vec![
        Vec3::new(-1., -1., 0.),
        Vec3::new(0., 1., 0.),
        Vec3::new(1., -1., 0.),
    ];
    data.colors = vec![[1., 0., 1., 128. / 255.]; 3];
    data.submeshes = vec![SubMesh {
        indices: vec![0, 1, 2],
        ..Default::default()
    }];
    e.gfx()?.meshes.insert(mid, data.into());
    let paint = |color| -> R<()> {
        let mut m = MaterialData {
            shader: Some(shader),
            ..Default::default()
        };
        m.colors.insert("_Color".into(), color);
        e.gfx()?.materials.insert(id, m.into());
        Ok(())
    };
    let ty = vm.find_type(asm, CB)?;
    let buf = Value::Object(vm.new_object(&ty)?);
    let _keep = vm.root(buf.as_object()?)?;
    let call = |vm: &mut Runtime, name: &str, args: &[Value]| -> anyhow::Result<()> {
        let method = vm.find_method(asm, CB, name, args.len())?;
        if name == "DrawMesh" {
            assert!(vm.assembly(asm)?.method(method.token)?.body.is_some());
        }
        let values = std::iter::once(buf.clone())
            .chain(args.iter().cloned())
            .collect::<Vec<_>>();
        vm.invoke(method, &values)?;
        Ok(())
    };
    call(&mut vm, ".ctor", &[])?;
    select(&e, Output::Texture(target))?;
    let pixel = |x: usize, y: usize| -> R<Vec<u8>> {
        let at = 4 * (32 * y + x);
        Ok(e.gfx()?.textures[&target].rgba[at..at + 4].to_vec())
    };
    let draw = |vm: &mut Runtime, z: f32| -> anyhow::Result<()> {
        let model = e
            .layouts
            .new_mat4(vm, Mat4::from_translation(Vec3::Z * z))?;
        call(
            vm,
            "DrawMesh",
            &[
                mesh.clone(),
                model,
                mat.clone(),
                Value::I32(0),
                Value::I32(0),
                Value::Null,
            ],
        )?;
        commandbuffer::execute(&e, vm, &buf)?;
        call(vm, "Clear", &[])
    };
    paint(Vec4::X + Vec4::W)?;
    let viewport = e.layouts.new_rect(&mut vm, [0., 0., 16., 16.])?;
    let scissor = e.layouts.new_rect(&mut vm, [8., 0., 8., 16.])?;
    call(&mut vm, "SetViewport", &[viewport])?;
    call(&mut vm, "EnableScissorRect", &[scissor])?;
    assert_eq!(pixel(9, 24)?, [0; 4]);
    draw(&mut vm, -0.5)?;
    assert_eq!(pixel(9, 24)?, [255, 0, 0, 255]);
    assert_eq!(pixel(6, 24)?, [0; 4]);
    assert_eq!(pixel(9, 8)?, [0; 4]);
    assert_eq!(pixel(17, 24)?, [0; 4]);
    paint(Vec4::Y + Vec4::W)?;
    call(&mut vm, "DisableScissorRect", &[])?;
    draw(&mut vm, 0.5)?;
    assert_eq!(pixel(6, 24)?, [0, 255, 0, 255]);
    assert_eq!(pixel(9, 24)?, [255, 0, 0, 255]);
    let color = e.layouts.new_color(&mut vm, [0.; 4])?;
    call(
        &mut vm,
        "ClearRenderTarget",
        &[Value::I32(1), Value::I32(0), color],
    )?;
    draw(&mut vm, 0.5)?;
    assert_eq!(pixel(9, 24)?, [0, 255, 0, 255]);
    assert_eq!(pixel(9, 8)?, [0; 4]);

    // UI is a translucent, two-sided overlay. Restrict it to the left
    // half in mesh coordinates. _TextureSampleAdd cancels the blue channel.
    let mut overlay = MaterialData {
        shader: Some(ui),
        render_queue: 3000,
        ..Default::default()
    };
    overlay.keywords.push("UNITY_UI_CLIP_RECT".into());
    overlay
        .colors
        .insert("_ClipRect".into(), Vec4::new(-1., -1., 0., 1.));
    overlay.colors.insert("_TextureSampleAdd".into(), -Vec4::Z);
    let viewport = e.layouts.new_rect(&mut vm, [0., 0., 32., 32.])?;
    call(&mut vm, "SetViewport", &[viewport])?;
    let outside = pixel(20, 24)?;
    e.gfx()?.materials.insert(id, overlay.into());
    draw(&mut vm, -0.75)?;
    assert_eq!(pixel(9, 24)?, [128, 127, 0, 255]);
    assert_eq!(pixel(20, 24)?, outside);
    // A later opaque draw between UI and the previous surface must pass depth.
    paint(Vec4::Z + Vec4::W)?;
    draw(&mut vm, 0.)?;
    assert_eq!(pixel(9, 24)?, [0, 0, 255, 255]);

    // A colorless parent writes a stencil bit inside its alpha-clipped
    // rect. Children can draw over the parent only where that bit is set.
    let mut mask = MaterialData {
        shader: Some(ui),
        render_queue: 3000,
        ..Default::default()
    };
    mask.floats.insert("_Stencil".into(), 2.);
    mask.floats.insert("_StencilOp".into(), 2.);
    mask.floats.insert("_ColorMask".into(), 0.);
    mask.keywords
        .extend(["UNITY_UI_CLIP_RECT".into(), "UNITY_UI_ALPHACLIP".into()]);
    mask.colors
        .insert("_ClipRect".into(), Vec4::new(-1., -1., 0., 1.));
    e.gfx()?.materials.insert(id, mask.into());
    draw(&mut vm, -0.75)?;
    assert_eq!(pixel(9, 24)?, [0, 0, 255, 255]);
    let mut child = MaterialData {
        shader: Some(ui),
        render_queue: 3000,
        ..Default::default()
    };
    child.floats.insert("_Stencil".into(), 2.);
    child.floats.insert("_StencilComp".into(), 3.);
    child.floats.insert("_StencilReadMask".into(), 2.);
    e.gfx()?.materials.insert(id, child.into());
    draw(&mut vm, -0.5)?;
    assert_eq!(pixel(9, 24)?, [128, 0, 255, 255]);
    assert_eq!(pixel(20, 24)?, [0, 0, 255, 255]);
    let clear = e.layouts.new_color(&mut vm, [0.; 4])?;
    call(
        &mut vm,
        "ClearRenderTarget",
        &[Value::I32(1), Value::I32(0), clear],
    )?;
    draw(&mut vm, -0.5)?;
    assert_eq!(pixel(9, 24)?, [128, 0, 255, 255]);
    Ok(())
}
