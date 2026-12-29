// SPDX-License-Identifier: MPL-2.0
use super::*;
use crate::native::world::Kind;
use crysirror_dotnet::clr::{Value, metadata::TypeSig};
use std::path::PathBuf;

fn live_ai_graphics() -> Result<Live> {
    let data = PathBuf::from(std::env::var_os("UNITY_AI_DATA").context("UNITY_AI_DATA")?);
    let qa = PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("UNITY_QA_STATE")?);
    let mut vfs = crysirror_runtime::vfs::DiskVfs::new(data.parent().context("game root")?, &qa)?;
    let client = ClientId(1);
    vfs.register(client, "unity", "weather-shader")?;
    Live::start(
        prepare(
            Config {
                data_dir: data.file_name().unwrap().to_str().unwrap().to_owned(),
                backend: Backend::Mono,
                canvas: None,
            },
            vfs.storage(client)?,
            Cancellation::default(),
        )?,
        0,
    )
}

#[test]
#[ignore = "requires original AI-Syoujyo data"]
fn installed_ai_shader_find_resolves_the_original_weather_program() -> Result<()> {
    let live = live_ai_graphics()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = e.managed_type(&vm, "UnityEngine.Shader")?;
    let find = vm.find_method(ty.assembly, "UnityEngine.Shader", "Find", 1)?;
    let missing = Value::Object(vm.string("Hidden/CrySirror/AbsentShader")?);
    let before = e.files()?.indexed_shader_count();
    for _ in 0..2 {
        let value = vm.invoke(find.clone(), std::slice::from_ref(&missing))?.context("missing shader")?;
        assert!(value.is_null());
        assert!(e.files()?.indexed_shader_count() > before);
    }
    let indexed = e.files()?.indexed_shader_count();
    let other = Value::Object(vm.string("Hidden/CrySirror/OtherAbsentShader")?);
    assert!(vm.invoke(find.clone(), &[other])?.context("second missing shader")?.is_null());
    assert_eq!(e.files()?.indexed_shader_count(), indexed);
    let name = Value::Object(vm.string("Enviro/WeatherMap")?);
    let shader = vm
        .invoke(find.clone(), std::slice::from_ref(&name))?
        .context("Shader.Find")?;
    let again = vm.invoke(find, &[name])?.context("Shader.Find again")?;
    {
        let w = e.world()?;
        let id = w.id(&shader)?;
        assert_eq!(w.id(&again)?, id);
        let asset = w.obj(id)?;
        assert_eq!(asset.class, 48);
        assert_eq!(asset.name, "Enviro/WeatherMap");
        let Kind::Asset(a) = &asset.kind else {
            bail!("expected shader asset")
        };
        let src = a.source.context("stored shader source")?;
        let files = e.files()?;
        assert_eq!(files.files[src.file].name, "resources.assets");
        assert_eq!(src.path_id, 117);
        assert_eq!(
            a.fields.as_ref().unwrap().array("platforms").unwrap().len(),
            1
        );
        eprintln!(
            "Shader.Find returned original {} object {}",
            files.files[src.file].name, src.path_id
        );
    }
    let mat = e.managed_type(&vm, "UnityEngine.Material")?;
    let material = Value::Object(vm.new_object(&mat)?);
    let asm = vm.assembly(mat.assembly)?;
    let ctor = asm.type_def(mat.token)?.methods.iter().copied().find(|&t| asm.method(t).is_ok_and(|m|
        m.name == ".ctor" && matches!(m.signature.params.as_slice(), [TypeSig::Class(token)] if asm.type_name(*token).as_deref().ok() == Some("UnityEngine.Shader"))
    )).context("Material(Shader)")?;
    vm.invoke(
        MethodHandle::new(mat.assembly, ctor),
        &[material.clone(), shader],
    )?;
    let method = |vm: &Runtime, name: &str| -> Result<MethodHandle> {
        let asm = vm.assembly(mat.assembly)?;
        let token = asm
            .type_def(mat.token)?
            .methods
            .iter()
            .copied()
            .find(|&token| {
                asm.method(token).is_ok_and(|m| {
                    m.name == name
                        && m.signature.params.len() == 2
                        && m.signature.params[0] == TypeSig::String
                })
            })
            .with_context(|| format!("Material.{name}(string, value)"))?;
        Ok(MethodHandle::new(mat.assembly, token))
    };
    for (name, val) in [
        ("_WindDir", [0.06, -0.03, 0., 0.]),
        ("_Location", [-0.25, 0.875, 0., 0.]),
    ] {
        let property = Value::Object(vm.string(name)?);
        let val = e.layouts.make(&mut vm, "UnityEngine.Vector4", &val)?;
        let setter = method(&vm, "SetVector")?;
        vm.invoke(setter, &[material.clone(), property, val])?;
    }
    for (name, val) in [("_AnimSpeedScale", 0.75), ("_Coverage", 0.4)] {
        let property = Value::Object(vm.string(name)?);
        let setter = method(&vm, "SetFloat")?;
        vm.invoke(setter, &[material.clone(), property, Value::F32(val)])?;
    }
    let tiling = Value::Object(vm.string("_Tiling")?);
    let set_int = method(&vm, "SetInt")?;
    vm.invoke(set_int, &[material.clone(), tiling, Value::I32(3)])?;
    let rt = e.managed_type(&vm, "UnityEngine.RenderTexture")?;
    let target = Value::Object(vm.new_object(&rt)?);
    let create_rt = vm.find_method(rt.assembly, "UnityEngine.RenderTexture", ".ctor", 3)?;
    vm.invoke(
        create_rt,
        &[target.clone(), Value::I32(4), Value::I32(2), Value::I32(0)],
    )?;
    let gfx = e.managed_type(&vm, "UnityEngine.Graphics")?;
    let asm = vm.assembly(gfx.assembly)?;
    let blit = asm.type_def(gfx.token)?.methods.iter().copied().find(|&t| asm.method(t).is_ok_and(|m|
        m.name=="Blit" && matches!(m.signature.params.as_slice(), [_,_,TypeSig::Class(token)] if asm.type_name(*token).as_deref().ok()==Some("UnityEngine.Material"))
    )).context("Graphics.Blit(Texture, RenderTexture, Material)")?;
    vm.invoke(
        MethodHandle::new(gfx.assembly, blit),
        &[Value::Null, target.clone(), material],
    )?;
    let id = e.world()?.id(&target)?;
    let pix = crate::native::bind::material::pixels(e, id)?.context("weather map pixels")?;
    assert_eq!(
        pix.rgba,
        std::sync::Arc::<[u8]>::from(
            [
                255, 0, 186, 0, 189, 0, 146, 0, 205, 0, 154, 0, 24, 0, 63, 0, 25, 0, 63, 0, 252, 0,
                177, 0, 228, 0, 165, 0, 255, 0, 198, 0
            ]
            .to_vec()
        )
    );
    // The next material samples the weather result and writes a scalar
    // transmittance to all four channels. A plain blit would preserve B and A.
    let find = vm.find_method(ty.assembly, "UnityEngine.Shader", "Find", 1)?;
    let name = Value::Object(vm.string("Enviro/ShadowCookie")?);
    let shader = vm.invoke(find, &[name])?.context("cookie shader")?;
    let cookie = Value::Object(vm.new_object(&mat)?);
    vm.invoke(
        MethodHandle::new(mat.assembly, ctor),
        &[cookie.clone(), shader],
    )?;
    let property = Value::Object(vm.string("_shadowIntensity")?);
    let setter = method(&vm, "SetFloat")?;
    vm.invoke(setter, &[cookie.clone(), property, Value::F32(1.)])?;
    let dest = Value::Object(vm.new_object(&rt)?);
    let create = vm.find_method(rt.assembly, "UnityEngine.RenderTexture", ".ctor", 3)?;
    vm.invoke(
        create,
        &[dest.clone(), Value::I32(4), Value::I32(2), Value::I32(0)],
    )?;
    // EnviroSky.PreInit IL_04e4 blits the weather texture before its
    // first write. Ensure the target exists and the shader still runs.
    let fresh = Value::Object(vm.new_object(&rt)?);
    let create = vm.find_method(rt.assembly, "UnityEngine.RenderTexture", ".ctor", 3)?;
    vm.invoke(
        create,
        &[fresh.clone(), Value::I32(4), Value::I32(2), Value::I32(0)],
    )?;
    let fresh_id = e.world()?.id(&fresh)?;
    assert!(!e.gfx()?.textures.contains_key(&fresh_id));
    vm.invoke(
        MethodHandle::new(gfx.assembly, blit),
        &[fresh, dest.clone(), cookie.clone()],
    )?;
    let dest_id = e.world()?.id(&dest)?;
    assert!(e.gfx()?.textures.contains_key(&fresh_id));
    assert_eq!(e.gfx()?.textures[&dest_id].rgba.as_ref(), &[255; 32]);
    vm.invoke(
        MethodHandle::new(gfx.assembly, blit),
        &[target, dest.clone(), cookie],
    )?;
    let result = crate::native::bind::material::pixels(e, dest_id)?.context("cookie output")?;
    let expected: Vec<_> = [0u8, 66, 50, 231, 230, 3, 27, 0]
        .into_iter()
        .flat_map(|v| [v; 4])
        .collect();
    assert_eq!(*result.rgba, expected);
    let set = vm.find_method(ty.assembly, "UnityEngine.Shader", "SetGlobalTextureImpl", 2)?;
    let get = vm.find_method(ty.assembly, "UnityEngine.Shader", "GetGlobalTextureImpl", 1)?;
    let key = Value::I32(e.gfx()?.property_id("_CloudMap"));
    vm.invoke(set.clone(), &[key.clone(), dest])?;
    let actual = vm
        .invoke(get.clone(), std::slice::from_ref(&key))?
        .context("global cookie")?;
    assert_eq!(e.world()?.id(&actual)?, dest_id);
    vm.invoke(set, &[key.clone(), Value::Null])?;
    assert!(vm.invoke(get, &[key])?.context("cleared global")?.is_null());

    Ok(())
}

#[test]
#[ignore = "requires original AI-Syoujyo UnityEngine assemblies"]
fn installed_ai_camera_render_clears_offscreen_rgba_and_preserves_depth_only_color() -> Result<()> {
    use crate::native::bind::{core, material};
    let live = live_ai_graphics()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let ty = e.managed_type(&vm, "UnityEngine.Camera")?;
    let go = core::create_game_object(e, &mut vm, None, "Offscreen camera", false)?;
    let id = core::add_component(e, &mut vm, go, &ty)?;
    let camera = e.world()?.wrapper(id)?;
    // EnviroSky disables its moon camera and calls Render explicitly.
    let behaviour = e.managed_type(&vm, "UnityEngine.Behaviour")?;
    let enable = vm.find_method(
        behaviour.assembly,
        "UnityEngine.Behaviour",
        "set_enabled",
        1,
    )?;
    vm.invoke(enable.clone(), &[camera.clone(), Value::I32(0)])?;
    let rt = e.managed_type(&vm, "UnityEngine.RenderTexture")?;
    let target = Value::Object(vm.new_object(&rt)?);
    let ctor = vm.find_method(rt.assembly, "UnityEngine.RenderTexture", ".ctor", 3)?;
    vm.invoke(
        ctor,
        &[target.clone(), Value::I32(4), Value::I32(3), Value::I32(0)],
    )?;
    let class = "UnityEngine.Camera";
    let set_target = vm.find_method(ty.assembly, class, "set_targetTexture", 1)?;
    let set_flags = vm.find_method(ty.assembly, class, "set_clearFlags", 1)?;
    let set_color = vm.find_method(ty.assembly, class, "set_backgroundColor", 1)?;
    let set_rect = vm.find_method(ty.assembly, class, "set_rect", 1)?;
    let render = vm.find_method(ty.assembly, class, "Render", 0)?;
    vm.invoke(set_target, &[camera.clone(), target.clone()])?;
    let rect = e.layouts.new_rect(&mut vm, [0.25, 0.25, 0.5, 0.5])?;
    vm.invoke(set_rect, &[camera.clone(), rect])?;
    let target_id = e.world()?.id(&target)?;
    let check_pixels = |expected: [u8; 4]| -> Result<u64> {
        let pix = material::pixels(e, target_id)?.context("rendered color attachment")?;
        assert_eq!((pix.width, pix.height), (4, 3));
        assert_eq!(pix.rgba, std::sync::Arc::<[u8]>::from(expected.repeat(12)));
        Ok(pix.revision)
    };
    // A partial backbuffer rect must still cover every offscreen texel.
    let color = e.layouts.new_color(&mut vm, [1., 0.25, 0., 0.5])?;
    vm.invoke(set_color.clone(), &[camera.clone(), color])?;
    vm.invoke(set_flags.clone(), &[camera.clone(), Value::I32(2)])?;
    vm.invoke(render.clone(), std::slice::from_ref(&camera))?;
    let revision = check_pixels([255, 64, 0, 128])?;
    let moon = e.layouts.new_color(&mut vm, [0., 0., 0., 1.])?;
    vm.invoke(set_color, &[camera.clone(), moon])?;
    for flag in [3, 4] {
        vm.invoke(set_flags.clone(), &[camera.clone(), Value::I32(flag)])?;
        vm.invoke(render.clone(), std::slice::from_ref(&camera))?;
        assert_eq!(check_pixels([255, 64, 0, 128])?, revision);
    }
    vm.invoke(set_flags, &[camera.clone(), Value::I32(2)])?;
    // Disabled cameras keep their pixels until explicitly rendered. Enabling
    // the same camera routes its automatic clear into the same attachment.
    crate::native::render::frame(e, &mut vm)?;
    assert_eq!(check_pixels([255, 64, 0, 128])?, revision);
    vm.invoke(enable, &[camera.clone(), Value::I32(1)])?;
    crate::native::render::frame(e, &mut vm)?;
    assert_ne!(check_pixels([0, 0, 0, 255])?, revision);
    Ok(())
}

#[test]
#[ignore = "requires original AI-Syoujyo UnityEngine assemblies"]
fn installed_ai_temporary_render_textures_reuse_free_leases_and_retire_inactive_ones() -> Result<()>
{
    let live = live_ai_graphics()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let class = "UnityEngine.RenderTexture";
    let rt = e.managed_type(&vm, class)?;
    let get = vm.find_method(rt.assembly, class, "GetTemporary", 2)?;
    let release = vm.find_method(rt.assembly, class, "ReleaseTemporary", 1)?;
    let is_created = vm.find_method(rt.assembly, class, "IsCreated", 0)?;
    let acquire = |vm: &mut Runtime, width| -> Result<Value> {
        Ok(vm
            .invoke(get.clone(), &[Value::I32(width), Value::I32(8)])?
            .context("temporary target")?)
    };
    let first = acquire(&mut vm, 4)?;
    let second = acquire(&mut vm, 4)?;
    let first_id = e.world()?.id(&first)?;
    let second_id = e.world()?.id(&second)?;
    assert_ne!(first_id, second_id);
    assert_eq!(
        vm.invoke(is_created.clone(), std::slice::from_ref(&first))?
            .unwrap()
            .as_i32()?,
        1
    );
    vm.invoke(release.clone(), std::slice::from_ref(&first))?;
    let different = acquire(&mut vm, 5)?;
    let different_id = e.world()?.id(&different)?;
    assert_ne!(different_id, first_id);
    let reused = acquire(&mut vm, 4)?;
    assert_eq!(e.world()?.id(&reused)?, first_id);
    vm.invoke(release.clone(), std::slice::from_ref(&reused))?;
    vm.invoke(release.clone(), std::slice::from_ref(&different))?;
    // Expired returned wrappers leave both the native and CLR registries.
    // The second target remains valid while a caller holds its lease.
    e.clock.lock().unwrap().frame += 3;
    crate::native::bind::rendertexture::prune(e, &mut vm)?;
    for id in [first_id, different_id] {
        assert!(!e.gfx()?.textures.contains_key(&id));
        assert!(!e.world()?.objects.contains_key(&id));
    }
    assert_eq!(
        vm.invoke(is_created, std::slice::from_ref(&second))?
            .unwrap()
            .as_i32()?,
        1
    );
    Ok(())
}

#[test]
#[ignore = "requires original AI-Syoujyo Enviro scene and assets"]
fn installed_ai_title_includes_the_enviro_moon_camera_inputs() -> Result<()> {
    use crate::native::assets::Source;
    let live = live_ai_graphics()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut files = e.files()?;
    let level = files.player_file("level3")?;
    let ids: Vec<_> = files.files[level]
        .file
        .objects
        .iter()
        .filter(|i| i.class_id == 114)
        .copied()
        .collect();
    for obj in ids {
        let src = Source {
            file: level,
            path_id: obj.path_id,
        };
        let bytes = files.files[level].file.bytes(&obj)?;
        let mut r = crate::Reader::new(&bytes);
        let _ = r.pptr64()?;
        let _ = r.bool()?;
        r.align()?;
        let script = r.pptr64()?;
        let Some(script_file) = files.resolve(level, script.file_id)? else {
            continue;
        };
        let Ok(script_obj) = files.decode(Source {
            file: script_file,
            path_id: script.path_id,
        }) else {
            continue;
        };
        if script_obj.string("m_ClassName") != Some("EnviroSky") {
            continue;
        }
        let sky = files.decode(src)?;
        let settings = sky.fields("skySettings").context("sky settings")?;
        let moon = sky
            .fields("Components")
            .and_then(|f| f.pptr("Moon"))
            .context("moon GameObject")?;
        let profile = sky.pptr("profile").context("Enviro profile")?;
        eprintln!(
            "Sky object {}: cloudsMode {:?}, renderMoon {:?}, moonPhaseMode {:?}, moon {:?}, profile {:?}, texture {:?}",
            src.path_id,
            sky.int("cloudsMode"),
            settings.get("renderMoon"),
            settings.get("moonPhaseMode"),
            moon,
            profile,
            settings.pptr("moonTexture")
        );
        let f = files
            .resolve(level, profile.file_id)?
            .context("profile file")?;
        let profile_data = files.decode(Source {
            file: f,
            path_id: profile.path_id,
        })?;
        if let Some(s) = profile_data.fields("skySettings") {
            eprintln!(
                "Profile: renderMoon {:?}, moonPhaseMode {:?}, texture {:?}, hdr {:?}",
                s.get("renderMoon"),
                s.get("moonPhaseMode"),
                s.pptr("moonTexture"),
                sky.get("HDR")
            );
        }
        let go = files.decode(Source {
            file: level,
            path_id: moon.path_id,
        })?;
        eprintln!(
            "Moon GameObject {:?} {:?}",
            go.string("m_Name"),
            go.get("m_Component")
        );
        assert!(!moon.is_null());
        return Ok(());
    }
    bail!("EnviroSky missing in player level3");
}

#[test]
#[ignore = "requires original AI 2018.2.21 player and title material"]
fn installed_ai_moon_shader_renders_the_original_textured_sphere() -> Result<()> {
    use crate::native::{
        assets::Source,
        bind::{core, material},
        loader,
    };
    let live = live_ai_graphics()?;
    let e = &live.session.as_ref().context("session")?.engine;
    let mut vm = live.domain.lock()?;
    let level = e.files()?.player_file("level3")?;
    let mat_id = loader::load(
        e,
        &mut vm,
        Source {
            file: level,
            path_id: 2,
        },
    )?
    .context("title material")?;
    let mat = e.world()?.wrapper(mat_id)?;
    let go_ty = e.managed_type(&vm, "UnityEngine.GameObject")?;
    let sphere = vm
        .invoke_static(
            go_ty.assembly,
            "UnityEngine.GameObject",
            "CreatePrimitive",
            &[Value::I32(0)],
        )?
        .context("Sphere")?;
    let go = e.world()?.id(&sphere)?;
    e.world()?.go_mut(go)?.layer = 31;
    let renderer = {
        let w = e.world()?;
        let id = w
            .go(go)?
            .components
            .iter()
            .copied()
            .find(|&i| w.obj(i).is_ok_and(|o| o.class == 23))
            .context("renderer")?;
        w.wrapper(id)?
    };
    let ty = e.managed_type(&vm, "UnityEngine.Renderer")?;
    let set = vm.find_method(ty.assembly, "UnityEngine.Renderer", "set_sharedMaterial", 1)?;
    vm.invoke(set, &[renderer, mat.clone()])?;
    let mt = e.managed_type(&vm, "UnityEngine.Material")?;
    let string = crysirror_dotnet::clr::TypeHandle::builtin(14);
    let float = crysirror_dotnet::clr::TypeHandle::builtin(12);
    let set_scalar = vm.find_method_by_signature(&mt, "SetFloat", &[string.clone(), float])?;
    let brightness = Value::Object(vm.string("_Brightness")?);
    vm.invoke(
        set_scalar.clone(),
        &[mat.clone(), brightness, Value::F32(0.5)],
    )?;
    let vec4 = e.managed_type(&vm, "UnityEngine.Vector4")?;
    let set_vec = vm.find_method_by_signature(&mt, "SetVector", &[string, vec4])?;
    for (name, value) in [
        ("_SunPosition", glam::Vec4::new(1., 0., -1., 0.)),
        ("_MoonPosition", glam::Vec4::ZERO),
    ] {
        let name = Value::Object(vm.string(name)?);
        let v = e
            .layouts
            .make(&mut vm, "UnityEngine.Vector4", &value.to_array())?;
        vm.invoke(set_vec.clone(), &[mat.clone(), name, v])?;
    }
    let cam_ty = e.managed_type(&vm, "UnityEngine.Camera")?;
    let cam_go = core::create_game_object(e, &mut vm, None, "Lunar camera test", false)?;
    let cam_id = core::add_component(e, &mut vm, cam_go, &cam_ty)?;
    let cam = e.world()?.wrapper(cam_id)?;
    let tr = e.world()?.transform_of(cam_go)?;
    e.world()?
        .set_world_position(tr, glam::Vec3::new(0., 0., -1.5))?;
    let rt = e.managed_type(&vm, "UnityEngine.RenderTexture")?;
    let get = vm.find_method(rt.assembly, "UnityEngine.RenderTexture", "GetTemporary", 2)?;
    let target = vm
        .invoke(get, &[Value::I32(64), Value::I32(64)])?
        .context("render target")?;
    let col = e.layouts.new_color(&mut vm, [0., 0., 0., 1.])?;
    for (name, v) in [
        ("set_targetTexture", target.clone()),
        ("set_clearFlags", Value::I32(2)),
        ("set_backgroundColor", col),
        ("set_cullingMask", Value::I32(i32::MIN)),
    ] {
        let m = vm.find_method(cam_ty.assembly, "UnityEngine.Camera", name, 1)?;
        vm.invoke(m, &[cam.clone(), v])?;
    }
    let render = vm.find_method(cam_ty.assembly, "UnityEngine.Camera", "Render", 0)?;
    vm.invoke(render.clone(), std::slice::from_ref(&cam))?;
    let id = e.world()?.id(&target)?;
    let p = material::pixels(e, id)?.context("camera result")?;
    let samples = |pairs: &[(usize, usize)]| {
        pairs
            .iter()
            .map(|&(x, y)| p.rgba[(y * 64 + x) * 4..(y * 64 + x + 1) * 4].to_vec())
            .collect::<Vec<_>>()
    };
    let points = [
        (0, 0),
        (18, 32),
        (24, 28),
        (32, 32),
        (37, 39),
        (48, 32),
        (63, 63),
    ];
    eprintln!("original moon sphere {:?}: {:?}", points, samples(&points));
    // Independent oracle intersects pixel rays with the installed mesh,
    // decodes the authored BC1 chain with a DDS decoder and evaluates the
    // original D3D11 SHDR pixel bytecode at the interpolated attributes.
    let expected = [
        [0, 0, 0, 255u8],
        [49, 49, 49, 255],
        [102, 101, 102, 255],
        [107, 106, 106, 255],
        [105, 104, 103, 255],
        [85, 85, 85, 255],
        [0, 0, 0, 255],
    ];
    for ((x, y), (actual, reference)) in points
        .into_iter()
        .zip(samples(&points).into_iter().zip(expected))
    {
        ensure!(
            actual
                .iter()
                .zip(reference)
                .all(|(&a, b)| a.abs_diff(b) <= 1),
            "moon sample at {x},{y}: {actual:?} expected {reference:?}"
        );
    }
    ensure!(
        p.rgba.chunks_exact(4).filter(|c| c[0] > 0).count() > 200,
        "moon geometry drew no light"
    );
    let once = samples(&points);
    let destination =
        PathBuf::from(std::env::var_os("UNITY_QA_STATE").context("QA output directory")?);
    std::fs::write(
        destination.join("moon-camera.png"),
        crysirror_image::encode_png(&crysirror_image::ImageSurface {
            width: p.width,
            height: p.height,
            rgba: p.rgba.to_vec(),
        })?,
    )?;
    let flags = vm.find_method(cam_ty.assembly, "UnityEngine.Camera", "set_clearFlags", 1)?;
    let mask = vm.find_method(cam_ty.assembly, "UnityEngine.Camera", "set_cullingMask", 1)?;
    vm.invoke(flags.clone(), &[cam.clone(), Value::I32(3)])?;
    for (layers, factor) in [(0, 1u8), (i32::MIN, 2)] {
        vm.invoke(mask.clone(), &[cam.clone(), Value::I32(layers)])?;
        vm.invoke(render.clone(), std::slice::from_ref(&cam))?;
        let after = material::pixels(e, id)?.context("subsequent camera result")?;
        for (&(x, y), original) in points.iter().zip(&once) {
            let i = (y * 64 + x) * 4;
            for c in 0..3 {
                ensure!(
                    after.rgba[i + c].abs_diff(original[c].saturating_mul(factor)) <= 1,
                    "camera culling or additive blend at ({x},{y})"
                );
            }
        }
    }
    let shader = material::find_shader(e, &mut vm, "Enviro/MoonShaderPhased")?
        .context("original phased shader")?;
    let shader = e.world()?.wrapper(shader)?;
    let set_shader = vm.find_method(mt.assembly, "UnityEngine.Material", "set_shader", 1)?;
    vm.invoke(set_shader, &[mat.clone(), shader])?;
    vm.invoke(flags, &[cam.clone(), Value::I32(2)])?;
    let phase_name = Value::Object(vm.string("_Phase")?);
    for (phase, expected) in [
        (
            0.25,
            [
                [0, 0, 0, 255u8],
                [37, 37, 37, 191],
                [91, 88, 89, 255],
                [109, 107, 106, 255],
                [112, 109, 108, 255],
                [62, 61, 62, 255],
                [0, 0, 0, 255],
            ],
        ),
        (
            -0.5,
            [
                [0, 0, 0, 255],
                [0, 0, 0, 255],
                [0, 0, 0, 255],
                [1, 1, 1, 252],
                [13, 12, 12, 217],
                [2, 2, 2, 224],
                [0, 0, 0, 255],
            ],
        ),
    ] {
        vm.invoke(
            set_scalar.clone(),
            &[mat.clone(), phase_name.clone(), Value::F32(phase)],
        )?;
        vm.invoke(render.clone(), std::slice::from_ref(&cam))?;
        let after = material::pixels(e, id)?.context("phased camera result")?;
        for (&(x, y), reference) in points.iter().zip(expected) {
            let i = (y * 64 + x) * 4;
            ensure!(
                after.rgba[i..i + 4]
                    .iter()
                    .zip(reference)
                    .all(|(&a, b)| a.abs_diff(b) <= 1),
                "phase {phase} ({x},{y}) {:?}, expected {reference:?}",
                &after.rgba[i..i + 4]
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires original AI-Syoujyo title assets"]
fn installed_ai_sky_camera_resolves_both_original_passes_and_cube_bindings() -> Result<()> {
    use crate::native::{assets::Source, bind::core, loader, render::skybox};
    let live = live_ai_graphics()?;
    let e = &live.session.as_ref().context("session")?.engine;
    let mut vm = live.domain.lock()?;
    let level = e.files()?.player_file("level3")?;
    let id = loader::load(
        e,
        &mut vm,
        Source {
            file: level,
            path_id: 1,
        },
    )?
    .context("original title skybox")?;
    let render_settings = e.managed_type(&vm, "UnityEngine.RenderSettings")?;
    let set_sky = vm.find_method(
        render_settings.assembly,
        "UnityEngine.RenderSettings",
        "set_skybox",
        1,
    )?;
    let original_material = e.world()?.wrapper(id)?;
    vm.invoke(set_sky.clone(), &[original_material])?;
    let go = core::create_game_object(e, &mut vm, None, "Sky camera", false)?;
    let camera = e.managed_type(&vm, "UnityEngine.Camera")?;
    let camera = core::add_component(e, &mut vm, go, &camera)?;
    let draw = skybox::prepare(e, &mut vm, camera)?.context("two-pass sky submission")?;
    assert_eq!(
        (draw.camera, draw.material, draw.geometry.len()),
        (camera, id, 1680)
    );
    assert_eq!(draw.sky_textures[0], None);
    assert_eq!(draw.sky_textures[3], None);
    assert_eq!(draw.cirrus_texture, None);
    for (slot, name) in [(1, "cube_enviro_stars"), (2, "cube_enviro_galaxy")] {
        let w = e.world()?;
        let cube = w.obj(draw.sky_textures[slot].context("cubemap texture binding")?)?;
        assert_eq!(cube.class, 89);
        assert_eq!(cube.name, name);
    }
    use crate::native::render::static_world::programs::{Programs, draw_sky};
    use crysirror_core::{
        Error as HostError, Result as HostResult,
        path::{Mount, VfsPath},
        service::{FileSystem, HostServices},
        state::Command,
    };
    use crysirror_scene::program::{
        Factor,
        cube::{Compression, Cube, CubePayload},
    };
    #[derive(Default)]
    struct Capture {
        cubes: Vec<Cube>,
        released: Vec<String>,
    }
    impl FileSystem for Capture {
        fn read(&mut self, _: ClientId, _: &VfsPath) -> HostResult<Vec<u8>> {
            Err(HostError::NotFound)
        }
        fn write_atomic(&mut self, _: ClientId, _: &VfsPath, _: &[u8]) -> HostResult<()> {
            Err(HostError::ReadOnly)
        }
    }
    impl HostServices for Capture {
        fn now_ms(&self) -> u64 {
            0
        }
        fn submit(&mut self, _: ClientId, _: &[Command]) -> HostResult<()> {
            unreachable!()
        }
        fn upload_model(&mut self, _: ClientId, id: u32, bytes: &[u8]) -> HostResult<VfsPath> {
            if let Ok(payload) = CubePayload::parse(bytes) {
                let mut raw_bytes = 0;
                let mut checksum = crc32fast::Hasher::new();
                payload.for_each_level(|_, _, raw| {
                    raw_bytes += raw.len();
                    checksum.update(raw);
                    Ok(())
                }).map_err(|err| HostError::Io(err.to_string()))?;
                assert_eq!(raw_bytes, 67_108_944);
                eprintln!("title sky cube: compressed={}, encoded_bytes={}, original_raw_crc32={:08x}",
                    payload.raw().is_none(), bytes.len(), checksum.finalize());
                self.cubes.push(payload.cube);
            }
            VfsPath::new(Mount::Asset, &format!("sky/{id}.glb"))
        }
        fn release_model(&mut self, _: ClientId, path: &VfsPath) -> HostResult<()> {
            self.released.push(path.relative().to_owned());
            Ok(())
        }
    }
    let mut host = Capture::default();
    let mut programs = Programs::default();
    let mut passes = vec![];
    for _ in 0..6 {
        programs.begin_frame();
        passes = draw_sky(
            &mut programs,
            e,
            &mut vm,
            &mut host,
            ClientId(1),
            &draw,
            [1920., 1080.],
        )?;
        programs.release_unused_cubes(&mut host, ClientId(1), &Default::default())?;
        if passes.len() == 2 {
            break;
        }
    }
    assert_eq!(passes.len(), 2, "{:?}", programs.failures);
    assert!(host.released.is_empty());
    assert_eq!(
        host.cubes,
        vec![
            Cube {
                edge: 4096,
                levels: 13,
                format: Compression::Bc1
            };
            2
        ]
    );
    assert!(
        passes
            .iter()
            .all(|p| p.validate().is_ok() && !p.state.depth_write)
    );
    assert!(passes[0].state.blend.is_none());
    let blend = passes[1].state.blend.unwrap()[0];
    assert_eq!(
        (blend.src, blend.dst),
        (Factor::SrcAlpha, Factor::OneMinusSrcAlpha)
    );
    assert_eq!(
        passes[0]
            .textures
            .iter()
            .filter(|t| t.image.is_some())
            .count(),
        2
    );
    assert!(passes[0].queue < passes[1].queue);
    programs.begin_frame();
    programs.release_unused_cubes(&mut host, ClientId(1), &Default::default())?;
    assert_eq!(host.released.len(), 2);
    // A camera-local material survives clearing RenderSettings. The
    // script accessor and renderer must agree on the serialized PPtr.
    let ty = e.managed_type(&vm, "UnityEngine.Skybox")?;
    let component = core::add_component(e, &mut vm, go, &ty)?;
    let obj = e.world()?.wrapper(component)?;
    let set = vm.find_method(ty.assembly, "UnityEngine.Skybox", "set_material", 1)?;
    let get = vm.find_method(ty.assembly, "UnityEngine.Skybox", "get_material", 0)?;
    let original = e.world()?.wrapper(id)?;
    vm.invoke(set.clone(), &[obj.clone(), original.clone()])?;
    let got = vm
        .invoke(get, std::slice::from_ref(&obj))?
        .context("camera sky")?;
    assert_eq!(e.world()?.id(&got)?, id);
    let (fields, _) = crate::native::bind::props::component_fields(e, component)?;
    assert_eq!(
        fields
            .pptr("m_CustomSkybox")
            .context("skybox PPtr")?
            .path_id,
        i64::from(id)
    );
    vm.invoke(set_sky.clone(), &[Value::Null])?;
    assert_eq!(skybox::prepare(e, &mut vm, camera)?.unwrap().material, id);
    vm.invoke(set, &[obj, Value::Null])?;
    assert!(skybox::prepare(e, &mut vm, camera)?.is_none());
    // Two active-scene switches must restore the first scene's live
    // material even when both instances refer to the same serialized level.
    let first = e.world()?.active_scene;
    let second = {
        let mut world = e.world()?;
        let file = world.scene(first).unwrap().source_file;
        let other = world.new_scene("Other", "", 0);
        let scene = world.scene_mut(other).unwrap();
        scene.source_file = file;
        scene.loaded = true;
        world.active_scene = other;
        other
    };
    vm.invoke(set_sky.clone(), &[original.clone()])?;
    assert_eq!(skybox::prepare(e, &mut vm, camera)?.unwrap().material, id);
    e.world()?.active_scene = first;
    assert!(skybox::prepare(e, &mut vm, camera)?.is_none());
    e.world()?.active_scene = second;
    assert_eq!(skybox::prepare(e, &mut vm, camera)?.unwrap().material, id);
    e.world()?.active_scene = first;
    crate::native::bind::auto::release_scene(e, second)?;
    vm.invoke(set_sky, &[original])?;
    assert_eq!(skybox::prepare(e, &mut vm, camera)?.unwrap().material, id);
    Ok(())
}

#[test]
#[ignore = "requires original AI-Syoujyo title scenes and scripts"]
fn installed_ai_title_sky_parameters() -> Result<()> {
    use crate::native::{
        bind::{camera, material},
        render::skybox,
    };
    let mut live = live_ai_graphics()?;
    let mut title_material = None;
    for frame in 0..1100 {
        live.update(frame * 16)?;
        let e = &live.session.as_ref().context("session")?.engine;
        let mut vm = live.domain.lock()?;
        let scene = {
            let w = e.world()?;
            w.scene(w.active_scene)
                .map(|s| s.name.clone())
                .unwrap_or_default()
        };
        if !matches!(scene.as_str(), "Title" | "map_title") {
            continue;
        }
        for cam in camera::cameras(e)? {
            let Some(sky) = skybox::prepare(e, &mut vm, cam)? else {
                continue;
            };
            if !sky.sky_textures[1..=2].iter().all(Option::is_some) {
                continue;
            }
            let m = material::material(e, &mut vm, sky.material)?;
            if scene == "Title" {
                title_material = Some(sky.material);
                continue;
            }
            assert_ne!(
                sky.material,
                title_material.context("script-created title sky")?
            );
            // The second scene uses a different material. Scattering inputs
            // supplied by the weather script must remain available globally.
            let g = e.gfx()?;
            for key in ["_SkyLuminance", "_Exposure", "_SunIntensity"] {
                assert!(!m.floats.contains_key(key));
                assert!(
                    g.global_floats
                        .get(key)
                        .is_some_and(|v| *v > 0. && v.is_finite()),
                    "{key}"
                );
            }
            let sun = g
                .global_vectors
                .get("_SunDir")
                .context("global sun direction")?;
            assert!((sun.truncate().length() - 1.).abs() < 0.001);
            return Ok(());
        }
    }
    bail!("no title map sky after 1100 updates")
}

#[test]
#[ignore = "requires original AI-Syoujyo data"]
fn installed_ai_bc_base_transport_preserves_texture_channels_and_mip_chain() -> Result<()> {
    use crate::native::bind::material;
    use crysirror_scene::program::{decode_texture_surface, encode_rgba_texture_pixels};
    let live = live_ai_graphics()?;
    let e = &live.session.as_ref().context("Mono session")?.engine;
    let mut vm = live.domain.lock()?;
    let assets: Vec<_> = {
        let files = e.files()?;
        files.files.iter().enumerate()
            .flat_map(|(index, file)| file.file.objects.iter().filter(|obj| obj.class_id == 28)
                .map(move |obj| crate::native::assets::Source { file: index, path_id: obj.path_id }))
            .collect()
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut largest = 0;
    let mut matched = 0;
    for src in assets.into_iter().take(400) {
        let fields = e.files()?.decode(src)?;
        let format = fields.int("m_TextureFormat").unwrap_or(0);
        if !matches!(format, 10 | 12 | 25) { continue; }
        let size = fields.int("m_Width").unwrap_or(0).max(fields.int("m_Height").unwrap_or(0));
        if seen.contains(&(format, size)) { continue; }
        let texture = crate::native::loader::load_pptr(e, &mut vm, src.file, crate::PPtr { file_id: 0, path_id: src.path_id })?;
        let id = e.world()?.id(&texture)?;
        let Some(old) = material::model_pixels(e, id)? else { continue; };
        let Some((cost, compact)) = material::compact_program_bc_base(e, id)? else { continue; };
        assert_eq!(cost as usize, old.rgba.len());
        let old = decode_texture_surface(&encode_rgba_texture_pixels(old.width, old.height, &old.rgba)?)?;
        let new = decode_texture_surface(&compact)?;
        assert_eq!(new, old);
        for srgb in [false, true] {
            assert_eq!(
                crysirror_asset::pbr::mip_chain(new.width, new.height, new.rgba.clone(), srgb),
                crysirror_asset::pbr::mip_chain(old.width, old.height, old.rgba.clone(), srgb),
            );
        }
        // Material reads cache an authoritative CPU surface. The producer
        // must no longer substitute a serialized backing for that texture.
        assert!(material::pixels(e, id)?.is_some());
        assert!(material::compact_program_bc_base(e, id)?.is_none());
        seen.insert((format, size));
        largest = largest.max(size);
        matched += 1;
        eprintln!("installed BC texture format={format} {}x{}: {} authored bytes, {} decoded",
            old.width, old.height, compact.len(), cost);
        if matched >= 12 && largest >= 2048 { break; }
    }
    assert!(matched >= 3 && largest >= 1024, "only {matched} original textures matched: {seen:?}");
    Ok(())
}
