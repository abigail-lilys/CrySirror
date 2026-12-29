// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::managed::Value as M;
use crate::native::{
    bind::{self, compute, readback},
    gfx::BufferRange,
    session,
};
use crysirror_dotnet::clr::Runtime;

fn constant(
    e: &Engine,
    id: i32,
    vm: &mut Runtime,
    key: &str,
    words: Vec<f32>,
) -> anyhow::Result<()> {
    let p = compute::new_buffer(e, vm, words.len() as i32, 4, 8)?;
    let (addr, _) = compute::batch_range(e, p as u32, 0, 0)?;
    vm.write_native(
        addr,
        &words
            .iter()
            .copied()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>(),
    )?;
    let mut gfx = e.gfx()?;
    let prop = gfx.property_id(key);
    gfx.compute_constants.insert(
        (id, prop),
        BufferRange {
            buffer: p,
            offset: 0,
            size: words.len() * 4,
        },
    );
    Ok(())
}

#[test]
#[ignore = "requires installed DXBC compute assets and original Mono module"]
fn original_hdrp_texture_dispatch() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [64, 64],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let ty = vm.find_type(asm, compute::CS)?;
    let rt = vm.find_type(asm, "UnityEngine.RenderTexture")?;
    let tint = vm.builtin("System.Int32");
    let texture = vm.find_type(asm, "UnityEngine.Texture")?;
    let attach = vm.find_method_by_signature(
        &ty,
        "SetTexture",
        &[tint.clone(), tint.clone(), texture, tint.clone()],
    )?;
    let run = vm.find_method(asm, compute::CS, "Dispatch", 4)?;
    let mut make = |array: bool| -> anyhow::Result<_> {
        let obj = vm.new_object(&rt)?;
        let mut f = rendertexture::defaults(2, 2);
        for (field, n) in [
            ("m_Dimension", if array { 5 } else { 2 }),
            ("m_VolumeDepth", if array { 2 } else { 1 }),
            ("m_GraphicsFormat", 52),
            ("m_Flags", 16),
        ] {
            props::set_field(&mut f, field, M::Int(n));
        }
        let id = material::new_asset(&e, &mut vm, obj, 84, "target", f)?;
        Ok((Value::Object(obj), id))
    };
    let (_, half_id) = make(true)?;
    props::update_fields(&e, half_id, |f| {
        props::set_field(f, "m_GraphicsFormat", M::Int(46));
        props::set_field(f, "m_Flags", M::Int(17));
    })?;
    let bind = |mip, element| -> anyhow::Result<View> {
        {
            let mut g = e.gfx()?;
            let p = g.property_id("_TestArray");
            g.compute_textures.insert(
                (123, 4, p),
                Binding::Direct {
                    id: half_id,
                    mip,
                    element,
                },
            );
        }
        Ok(View::resolve(&e, 123, 4, "_TestArray", 5, true)?)
    };
    assert!(bind(0, 1).is_err());
    assert!(bind(0, 2).is_err());
    assert!(bind(2, 3).is_err());
    let preview = bind(0, 3)?.snapshot(&e, true, &mut 128)?;
    assert!(!e.gfx()?.textures.contains_key(&half_id));
    assert_eq!(preview.levels[0].len(), 8);
    rendertexture::ensure_pixels(&e, half_id)?;
    assert_eq!(
        bind(0, 0)?.snapshot(&e, true, &mut 128)?.levels[0],
        preview.levels[0]
    );
    rendertexture::clear_color(&e, half_id, [1.0004, -3., 2., 0.])?;
    let mip = bind(1, 3)?;
    let mut copy = mip.snapshot(&e, true, &mut 32)?;
    copy.levels[0][1] = [4., -6., 0., 0.].map(f32::to_bits);
    mip.publish(&e, copy)?;
    let (raw, dims) = readback::capture(&e, half_id, 0, None, None)?.unwrap();
    assert_eq!(dims, [2, 2, 2]);
    assert_eq!(raw, vec![[0, 60, 0, 194].repeat(4); 2]);
    let (raw, dims) = readback::capture(&e, half_id, 1, None, Some(20))?.unwrap();
    assert_eq!(dims, [1, 1, 2]);
    assert_eq!(
        raw[1],
        [4f32, -6., 0., 1.]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect::<Vec<_>>()
    );
    {
        let mut g = e.gfx()?;
        let key = g.property_id("_TestArray");
        let tex = g.property_id("_GlobalArray");
        g.compute_textures
            .insert((123, 4, key), Binding::Global(tex));
        g.global_textures.insert("_GlobalArray".to_owned(), half_id);
    }
    let read = View::resolve(&e, 123, 4, "_TestArray", 5, false)?;
    assert!(read.snapshot(&e, false, &mut 159).is_err());
    let data = read.snapshot(&e, false, &mut 160)?;
    assert_eq!(data.levels[0], vec![[1., -3., 0., 1.].map(f32::to_bits); 8]);
    assert_eq!(data.levels[1][1], [4., -6., 0., 1.].map(f32::to_bits));
    let (src, sid) = make(true)?;
    let (dst, did) = make(true)?;
    let (exposure, xid) = make(false)?;
    let write = |id, values: Vec<[f32; 4]>| {
        let view = View {
            id,
            mip: 0,
            layers: Some(2),
            channels: 4,
            encoding: cs::Encoding::Float,
            render: true,
        };
        view.publish(
            &e,
            cs::Image {
                width: 2,
                height: 2,
                layers: Some(2),
                channels: 4,
                encoding: cs::Encoding::Float,
                levels: vec![values.iter().map(|p| p.map(f32::to_bits)).collect()],
            },
        )
    };
    let source: Vec<_> = (0..8).map(|i| [i as f32 * 0.5, 2., -1., 3.]).collect();
    let mut seen = [false; 8];
    for (case, k, fields) in compute::kernel::tests::original_programs(&[
        ("Exposure", "KReset"),
        ("ApplyExposure", "KMain"),
        ("GTAOCopyHistory", "GTAODenoise_CopyHistory"),
        ("DepthOfFieldCoC", "KMainManual"),
        ("NaNKiller", "KMain"),
        ("Exposure", "KFixedExposure"),
        ("Exposure", "KManualCameraExposure"),
        ("DepthOfFieldMipSafe", "KMain"),
    ])? {
        let exposure_out = matches!(case, 0 | 5 | 6);
        let cbuffer = if matches!(case, 5 | 6) {
            use compute::kernel::{name, record, select, table};
            let variant = select(record(&table(&fields).unwrap()[k]).unwrap(), &[], &[]).unwrap();
            let entries = variant.array("cbs").unwrap();
            assert_eq!(entries.len(), 1);
            Some(name(record(&entries[0]).unwrap()).unwrap().to_owned())
        } else {
            None
        };
        let obj = vm.new_object(&ty)?;
        let id = material::new_asset(&e, &mut vm, obj, 72, "compute", fields)?;
        let shader = Value::Object(obj);
        let kernel = Value::I32(k as i32);
        let set = |vm: &mut Runtime, key: &str, v: &Value| -> anyhow::Result<()> {
            let pid = e.gfx()?.property_id(key);
            vm.invoke(
                attach.clone(),
                &[
                    shader.clone(),
                    kernel.clone(),
                    Value::I32(pid),
                    v.clone(),
                    Value::I32(0),
                ],
            )?;
            Ok(())
        };
        let dispatch = |vm: &mut Runtime| {
            vm.invoke(
                run.clone(),
                &[
                    shader.clone(),
                    kernel.clone(),
                    Value::I32(1),
                    Value::I32(1),
                    Value::I32(if exposure_out { 1 } else { 2 }),
                ],
            )
        };
        let mut input = source.clone();
        if case == 4 {
            input[4][0] = f32::NAN;
            input[7][1] = f32::NEG_INFINITY;
        }
        write(sid, input.clone())?;
        write(did, vec![[101.; 4]; 8])?;
        let output = if exposure_out { xid } else { did };
        if !exposure_out {
            set(
                &mut vm,
                if case == 3 {
                    "_CameraDepthTexture"
                } else {
                    "_InputTexture"
                },
                &src,
            )?;
        }
        if let Some(key) = cbuffer {
            // EV compensation 1. Fixed EV 4. Manual EV log2(4*4/2 * 100/100) = 3.
            constant(
                &e,
                id,
                &mut vm,
                &key,
                vec![1., 4., 2., 100., 0., 0., 2., 0.],
            )?;
        }
        if exposure_out || case == 1 {
            rendertexture::clear_color(&e, xid, [1., 0., 0., 1.])?;
        }
        if case == 1 {
            set(&mut vm, "_ExposureTexture", &exposure)?;
            let mut params = vec![0.; 283 * 4];
            params[282 * 4 + 1] = 2.;
            constant(&e, id, &mut vm, "ShaderVariablesGlobal", params)?;
        }
        if case == 3 {
            let mut params = vec![0.; 46 * 4];
            params[45 * 4 + 2] = 1.;
            params[45 * 4 + 3] = 1.;
            constant(&e, id, &mut vm, "ShaderVariablesGlobal", params)?;
            constant(&e, id, &mut vm, "cb0", vec![0., 0.5, 0.75, 1.])?;
        }
        if case == 7 {
            // Sample at the center and beyond the edges of each 2x2 slice.
            // The four outputs use four, two, two and one source pixels.
            let mut params = vec![0.; 44 * 4];
            params[43 * 4..43 * 4 + 2].copy_from_slice(&[1., 1.]);
            constant(&e, id, &mut vm, "ShaderVariablesGlobal", params)?;
            constant(&e, id, &mut vm, "cb0", vec![0., 0., 1., 1.])?;
        }
        let key = if case == 3 {
            "_OutputCoCTexture"
        } else {
            "_OutputTexture"
        };
        set(&mut vm, key, if exposure_out { &exposure } else { &dst })?;
        dispatch(&mut vm)?;
        let result = stored(&e, output, 0)?.expect("published compute output");
        for (i, words) in result.pixels.iter().enumerate() {
            let [r, g, b, _] = input[i];
            let want = match case {
                0 => {
                    if i == 0 {
                        [1., 0., 1., 1.]
                    } else {
                        [1., 0., 0., 1.]
                    }
                }
                1 => [2. * r, 2. * g, 2. * b, 2. * r],
                2 => input[i],
                3 => {
                    let z = 1. / (r + 1.);
                    [(4. * (z - 0.75)).clamp(0., 1.) - (1. - 2. * z).clamp(0., 1.); 4]
                }
                4 => {
                    if i == 4 || i == 7 {
                        [0.; 4]
                    } else {
                        [r, g, b, r]
                    }
                }
                5 | 6 if i > 0 => [1., 0., 0., 1.],
                5 => [0.0625, 3., 0.0625, 0.0625],
                6 => [0.125, 2., 0.125, 0.125],
                7 => {
                    let red = [0.75, 1., 1.25, 1.5][i % 4] + (i / 4) as f32 * 2.;
                    [red, 2., -1., red]
                }
                _ => unreachable!(),
            };
            assert_eq!(words.map(f32::from_bits), want, "case {case} texel {i}");
        }
        if case == 0 {
            // Record a second exposure reset against a texture obtained via
            // the engine's own RenderTargetIdentifier conversion. The old
            // shader binding and both targets must survive until submission.
            let cmd = vm.find_type(asm, "UnityEngine.Rendering.CommandBuffer")?;
            let c = Value::Object(vm.new_object(&cmd)?);
            let _root = vm.root(c.as_object()?)?;
            vm.invoke(
                vm.find_method(asm, "UnityEngine.Rendering.CommandBuffer", ".ctor", 0)?,
                std::slice::from_ref(&c),
            )?;
            let rti = vm.find_type(asm, "UnityEngine.Rendering.RenderTargetIdentifier")?;
            let tex = vm.find_type(asm, "UnityEngine.Texture")?;
            let convert = vm.find_method_by_signature(&rti, "op_Implicit", &[tex])?;
            let target = vm
                .invoke(convert, std::slice::from_ref(&exposure))?
                .unwrap();
            let record = vm.find_method_by_signature(
                &cmd,
                "SetComputeTextureParam",
                &[ty.clone(), tint.clone(), tint.clone(), rti],
            )?;
            let p = e.gfx()?.property_id(key);
            vm.invoke(
                record,
                &[
                    c.clone(),
                    shader.clone(),
                    kernel.clone(),
                    Value::I32(p),
                    target,
                ],
            )?;
            let submit = vm.find_method(
                asm,
                "UnityEngine.Rendering.CommandBuffer",
                "Internal_DispatchCompute",
                5,
            )?;
            vm.invoke(
                submit,
                &[
                    c.clone(),
                    shader.clone(),
                    kernel.clone(),
                    Value::I32(1),
                    Value::I32(1),
                    Value::I32(1),
                ],
            )?;
            rendertexture::clear_color(&e, xid, [0.; 4])?;
            set(&mut vm, key, &Value::Null)?;
            assert_eq!(stored(&e, xid, 0)?.unwrap().pixels[0], [0; 4]);
            assert!(!e.gfx()?.compute_textures.contains_key(&(id, k as i32, p)));
            bind::commandbuffer::execute(&e, &mut vm, &c)?;
            let fresh = stored(&e, xid, 0)?.unwrap();
            assert_eq!(fresh.pixels[0], [1., 0., 1., 1.].map(f32::to_bits));
            assert_eq!(fresh.pixels[1..], [[0; 4]; 3]);
        }
        if case == 2 {
            let (bytes, dims) =
                readback::capture(&e, did, 0, Some([0, 1, 0, 1, 1, 1]), None)?.unwrap();
            assert_eq!(dims, [1, 1, 1]);
            assert_eq!(
                bytes[0],
                source[6]
                    .iter()
                    .copied()
                    .flat_map(f32::to_le_bytes)
                    .collect::<Vec<_>>()
            );
            set(&mut vm, key, &src)?;
            assert!(compute::execute::run(&e, &mut vm, id, k as i32, [1; 3]).is_err());
            assert_eq!(*stored(&e, sid, 0)?.unwrap().pixels, *result.pixels);
        }
        seen[case] = true;
    }
    assert_eq!(seen, [true; 8]);
    Ok(())
}

#[test]
#[ignore = "requires original HDRP compute programs and UnityEngine.CoreModule.dll"]
fn original_hdrp_mip_groups() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [64, 64],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let cs_ty = vm.find_type(asm, compute::CS)?;
    let rt = vm.find_type(asm, "UnityEngine.RenderTexture")?;
    let tint = vm.builtin("System.Int32");
    let texture = vm.find_type(asm, "UnityEngine.Texture")?;
    let attach = vm.find_method_by_signature(
        &cs_ty,
        "SetTexture",
        &[tint.clone(), tint.clone(), texture, tint],
    )?;
    let dispatch = vm.find_method(asm, compute::CS, "Dispatch", 4)?;
    let w = 32usize;
    let h = 16usize;
    let make = |vm: &mut Runtime| -> anyhow::Result<_> {
        let obj = vm.new_object(&rt)?;
        let mut f = rendertexture::defaults(w as i32, h as i32);
        for (s, v) in [
            ("m_Dimension", 5),
            ("m_VolumeDepth", 2),
            ("m_GraphicsFormat", 52),
            ("m_Flags", 17),
        ] {
            props::set_field(&mut f, s, M::Int(v));
        }
        let id = material::new_asset(&e, vm, obj, 84, "target", f)?;
        Ok((Value::Object(obj), id))
    };
    let pixel = |x: usize, y: usize, z: usize| {
        let a = (x * x + 3 * y + 1000 * z) as f32;
        [a, 2. * a, -a, 1. - a * 0.5]
    };
    let source = (0..w * h * 2)
        .map(|i| pixel(i % w, i / w % h, i / (w * h)).map(f32::to_bits))
        .collect::<Vec<_>>();
    let mut seen = [false; 5];
    for (case, k, fields) in compute::kernel::tests::original_programs(&[
        ("DepthOfFieldMip", "KMainColor"),
        ("DepthOfFieldMip", "KMainColorAlpha"),
        ("DepthOfFieldMip", "KMainCoC"),
        ("DepthOfFieldMip", "KMainColorCopy"),
        ("DepthOfFieldMip", "KMainColorCopyAlpha"),
    ])? {
        let (src, sid) = make(&mut vm)?;
        let (dst, did) = if case >= 3 {
            make(&mut vm)?
        } else {
            (src.clone(), sid)
        };
        View {
            id: sid,
            mip: 0,
            layers: Some(2),
            channels: 4,
            encoding: cs::Encoding::Float,
            render: true,
        }
        .publish(
            &e,
            cs::Image {
                width: w as u32,
                height: h as u32,
                layers: Some(2),
                channels: 4,
                encoding: cs::Encoding::Float,
                levels: vec![source.clone()],
            },
        )?;
        let obj = vm.new_object(&cs_ty)?;
        material::new_asset(&e, &mut vm, obj, 72, "compute", fields)?;
        let shader = Value::Object(obj);
        let kernel = Value::I32(k as i32);
        let set = |vm: &mut Runtime, name: &str, t: &Value, mip| -> anyhow::Result<()> {
            let id = e.gfx()?.property_id(name);
            vm.invoke(
                attach.clone(),
                &[
                    shader.clone(),
                    kernel.clone(),
                    Value::I32(id),
                    t.clone(),
                    Value::I32(mip),
                ],
            )?;
            Ok(())
        };
        set(&mut vm, "_InputTexture", &src, 0)?;
        if case >= 3 {
            set(&mut vm, "_OutputTexture", &dst, 0)?;
        }
        for level in 1..=4 {
            set(&mut vm, &format!("_OutputMip{level}"), &dst, level)?;
        }
        vm.invoke(
            dispatch.clone(),
            &[shader, kernel, Value::I32(2), Value::I32(1), Value::I32(2)],
        )?;
        let channels = match case {
            2 => 1,
            0 | 3 => 3,
            _ => 4,
        };
        for level in 0..=4 {
            let image = stored(&e, did, level)?.expect("missing dispatch mip");
            let size = 1usize << level;
            let (mw, mh) = (w / size, h / size);
            assert_eq!(
                (image.width, image.height, image.pixels.len()),
                (mw as u32, mh as u32, mw * mh * 2)
            );
            for (i, actual) in image.pixels.iter().enumerate() {
                let (x, y, z) = (i % mw, i / mw % mh, i / (mw * mh));
                let mut expected = [0.; 4];
                for row in y * size..(y + 1) * size {
                    for col in x * size..(x + 1) * size {
                        let sample = pixel(col, row, z);
                        for j in 0..channels {
                            expected[j] += sample[j] / (size * size) as f32;
                        }
                    }
                }
                assert_eq!(
                    &actual.map(f32::from_bits)[..channels],
                    &expected[..channels],
                    "kernel {case} mip {level} ({x},{y},{z})"
                );
            }
        }
        seen[case] = true;
    }
    assert!(seen.into_iter().all(|ok| ok));
    Ok(())
}

#[test]
#[ignore = "requires installed DXBC compute assets and original Mono module"]
fn original_hdrp_sampled_clouds() -> anyhow::Result<()> {
    let dir = std::path::PathBuf::from(std::env::var("UNITY_FRAMEWORK_DIR")?);
    let mut vm = Runtime::with_game_config(Default::default());
    let asm = vm.load_assembly(&std::fs::read(dir.join("UnityEngine.CoreModule.dll"))?)?;
    let e = session::empty_engine_for_target(
        &std::env::var("UNITY_FRAMEWORK_VERSION")?,
        [64, 64],
        Some(24),
    );
    bind::install(&mut vm, &e);
    let ty = vm.find_type(asm, compute::CS)?;
    let rt = vm.find_type(asm, "UnityEngine.RenderTexture")?;
    let tint = vm.builtin("System.Int32");
    let texture = vm.find_type(asm, "UnityEngine.Texture")?;
    let attach = vm.find_method_by_signature(
        &ty,
        "SetTexture",
        &[tint.clone(), tint.clone(), texture, tint.clone()],
    )?;
    let run = vm.find_method(asm, compute::CS, "Dispatch", 4)?;
    let mut seen = [false; 4];
    for (case, k, fields) in compute::kernel::tests::original_programs(&[
        ("CloudCompositor", "SHADOWMAP"),
        ("CloudCompositor", "REFLECTION"),
        ("ExpanseCommon", "LERP2D"),
        ("ExpanseCommon", "LERP2D_AMORTIZED"),
    ])? {
        let array = case < 2;
        let mut make = |pixels: Vec<[f32; 4]>, layered: bool| -> anyhow::Result<_> {
            let obj = vm.new_object(&rt)?;
            let mut f = rendertexture::defaults(2, 2);
            let layers = layered.then_some(2);
            for (field, n) in [
                ("m_Dimension", if layered { 5 } else { 2 }),
                ("m_VolumeDepth", if layered { 2 } else { 1 }),
                ("m_GraphicsFormat", 52),
                ("m_Flags", 16),
            ] {
                props::set_field(&mut f, field, M::Int(n));
            }
            let id = material::new_asset(&e, &mut vm, obj, 84, "surface", f)?;
            View {
                id,
                mip: 0,
                layers,
                channels: 4,
                encoding: cs::Encoding::Float,
                render: true,
            }
            .publish(
                &e,
                cs::Image {
                    width: 2,
                    height: 2,
                    layers,
                    channels: 4,
                    encoding: cs::Encoding::Float,
                    levels: vec![pixels.iter().map(|p| p.map(f32::to_bits)).collect()],
                },
            )?;
            Ok((Value::Object(obj), id))
        };
        let grid = |i: usize| [1. + (i % 2) as f32, 0.25 * (1. + (i / 2) as f32), 0.5, 0.25];
        let b = [0.25, 2., 3., 0.75];
        let mut first: Vec<_> = (0..4).map(grid).collect();
        let mut second = vec![b; 4];
        if array {
            first.extend([b; 4]);
            second.extend([[2., 4., 6., 1.]; 4]);
        }
        let (a_tex, _) = make(first, array)?;
        let (b_tex, _) = make(second, array)?;
        let sentinel = [-7.; 4];
        let (out, oid) = make(vec![sentinel; 4], false)?;
        let (depth, did) = make(vec![sentinel; 4], false)?;
        let obj = vm.new_object(&ty)?;
        let id = material::new_asset(&e, &mut vm, obj, 72, "compute", fields)?;
        let shader = Value::Object(obj);
        let kernel = Value::I32(k as i32);
        let set = |vm: &mut Runtime, key: &str, v: &Value| -> anyhow::Result<()> {
            let pid = e.gfx()?.property_id(key);
            vm.invoke(
                attach.clone(),
                &[
                    shader.clone(),
                    kernel.clone(),
                    Value::I32(pid),
                    v.clone(),
                    Value::I32(0),
                ],
            )?;
            Ok(())
        };

        match case {
            0 => {
                set(&mut vm, "_CloudLightingFramebuffers", &a_tex)?;
                set(&mut vm, "_ShadowMapFramebuffer", &out)?;
            }
            1 => {
                set(&mut vm, "_CloudReflectionFramebuffers", &a_tex)?;
                set(&mut vm, "_CloudReflectionTFramebuffers", &b_tex)?;
                set(&mut vm, "_ReflectionLightingFramebuffer", &out)?;
                set(&mut vm, "_ReflectionTFramebuffer", &depth)?;
            }
            _ => {
                set(&mut vm, "_inA2D", &a_tex)?;
                set(&mut vm, "_inB2D", &b_tex)?;
                set(&mut vm, "_Target2D", &out)?;
            }
        }
        let mut expected = [sentinel; 4];
        let passes = [2, 1, 2, 4][case];
        for phase in 0..passes {
            let mut params = vec![0.; if array { 40 } else { 36 }];
            params[32..34].fill(2.);
            if array {
                params[28..30].fill(2.);
                params[36] = f32::from_bits(if phase == 0 { 2 } else { 0 });
            } else {
                params[28] = 0.25;
                params[29..31].fill(if case == 2 && phase == 1 { 2. } else { 1. });
                params[31] = f32::from_bits(phase);
            }
            constant(&e, id, &mut vm, "$Globals", params)?;
            vm.invoke(
                run.clone(),
                &[
                    shader.clone(),
                    kernel.clone(),
                    Value::I32(1),
                    Value::I32(1),
                    Value::I32(1),
                ],
            )?;
            let result = stored(&e, oid, 0)?.expect("color");
            assert_eq!(result.pixels.len(), 4);
            for i in 0..4 {
                let x = 1. + 0.5 * (i % 2) as f32;
                let y = 0.25 * (1. + 0.5 * (i / 2) as f32);
                expected[i] = match case {
                    0 if phase > 0 => [1.; 4],
                    0 => [x * b[0], y * b[1], 1., 1.],
                    1 => [x + b[0], y + b[1], 0.5 + b[2], 0.25 * b[3]],
                    // The table encodes x in bit 1, y in bit 0. Convert it to row-major order.
                    3 if i != [0, 3, 2, 1][phase as usize] => expected[i],
                    _ => {
                        // Twice the frequency samples the repeat seam, mixing all corners.
                        let a = if phase == 1 && case == 2 {
                            [1.5, 0.375, 0.5, 0.25]
                        } else {
                            grid(i)
                        };
                        [0, 1, 2, 0].map(|c| 0.75 * a[c] + 0.25 * b[c])
                    }
                };
                assert_eq!(
                    result.pixels[i].map(f32::from_bits),
                    expected[i],
                    "case {case} phase {phase} texel {i}"
                );
            }
            if case == 1 {
                let distance = stored(&e, did, 0)?.expect("reflection distance");
                assert_eq!(distance.pixels.as_slice(), [[1.125f32.to_bits(); 4]; 4]);
            }
        }
        seen[case] = true;
    }
    assert!(seen.into_iter().all(|s| s));
    Ok(())
}
