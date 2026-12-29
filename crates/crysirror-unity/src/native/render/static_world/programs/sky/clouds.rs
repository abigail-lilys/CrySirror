// SPDX-License-Identifier: MPL-2.0
//! Enviro's built-in camera volume pass. Use the installed controller to bind
//! its material and the actual program pair to ray-march the weather field.
//! Direct sky composition uses the far depth and full resolution, without
//! the image effect's low-resolution temporal reconstruction or fog.
use super::*;
use crate::native::world::Kind;
use crysirror_dotnet::clr::Runtime;

fn controller(e: &Engine, vm: &Runtime, camera: i32) -> Result<Option<i32>> {
    let w = e.world()?;
    for &id in &w.go(w.owner(camera)?)?.components {
        let o = w.obj(id)?;
        if matches!(&o.kind, Kind::Script(s) if s.enabled && s.awoken && !s.destroying)
            && vm.type_name(&o.ty)? == "EnviroSkyRendering"
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

fn fullscreen() -> MeshData {
    let mut data = MeshData::default();
    data.positions = vec![
        Vec3::new(-1., -1., 0.),
        Vec3::new(1., -1., 0.),
        Vec3::new(1., 1., 0.),
        Vec3::new(-1., 1., 0.),
    ];
    data.uv[0] = data
        .positions
        .iter()
        .map(|p| Vec4::new(p.x * 0.5 + 0.5, p.y * 0.5 + 0.5, 0., 1.))
        .collect();
    data.submeshes.push(SubMesh {
        topology: 0,
        base_vertex: 0,
        indices: vec![0, 1, 2, 2, 3, 0],
    });
    data
}

pub(super) fn draw(
    programs: &mut Programs,
    e: &Engine,
    vm: &mut Runtime,
    host: &mut dyn HostServices,
    client: ClientId,
    camera: i32,
    frame: &mut Frame,
    queue: u16,
) -> Result<Option<ProgramSpec>> {
    let Some(id) = controller(e, vm, camera)? else {
        return Ok(None);
    };
    if std::env::var_os("CRYSIRROR_UNITY_VOLUME_CLOUDS").is_some_and(|v| v == "0") {
        return Ok(None);
    }
    let (obj, ty) = {
        let w = e.world()?;
        let o = w.obj(id)?;
        (o.wrapper.object(), o.ty.clone())
    };
    let Some(method) = e.message(vm, &ty, "SetCloudProperties")? else {
        bail!("missing cloud material setup")
    };
    let mat = vm.get_field(obj, "mat")?;
    let Some(mid) = e.world()?.try_id(&mat) else {
        return Ok(None);
    };
    let m = material::material(e, vm, mid)?;
    let Some(shader) = m.shader else {
        return Ok(None);
    };
    if material::shader_info(e, shader)?.name != "Enviro/RaymarchClouds" {
        return Ok(None);
    }
    let Some(instance) = vm.invoke_static(ty.assembly, "EnviroSky", "get_instance", &[])? else {
        return Ok(None);
    };
    if instance.is_null()
        || !matches!(
            vm.get_field(instance.as_object()?, "cloudsMode")?
                .as_i32()?,
            1 | 2
        )
    {
        return Ok(None);
    }
    drop(m);
    vm.invoke(method, &[crysirror_dotnet::clr::Value::Object(obj)])?;
    let m = material::material(e, vm, mid)?;
    for key in ["_WeatherMap", "_Noise", "_NoiseLow", "_DetailNoise"] {
        ensure!(
            m.textures.get(key).is_some_and(|t| t.texture.is_some()),
            "unavailable cloud input {key}"
        );
    }
    // The blit vertex stream is clip-space. The controller supplies the
    // original inverse projection and rotation for the camera rays.
    frame.view = Mat4::IDENTITY;
    frame.projection = Mat4::IDENTITY;
    static QUAD: std::sync::OnceLock<MeshData> = std::sync::OnceLock::new();
    let Some(r) = resolve(
        programs,
        e,
        host,
        client,
        frame,
        &m,
        QUAD.get_or_init(fullscreen),
        i32::MIN + 1,
        (0, 0),
        false,
        false,
        PassChoice::Sky(0),
        Default::default(),
    )?
    else {
        return Ok(None);
    };
    let uniforms = constants(
        e,
        &r.translated,
        frame,
        Mat4::IDENTITY,
        &m,
        None,
        None,
        None,
        Default::default(),
    )?;
    let mut textures = r.textures;
    for t in &mut textures {
        // The geometry pass has not run yet. Only background rays survive
        // opaque rendering. The reversed camera depth of the sky is zero.
        if t.scene == Some(sp::SceneTexture::ReversedDepth) {
            t.scene = None;
            t.image = None;
            t.fallback = [0.; 4];
        }
    }
    let mut state = r.state;
    state.cull = sp::Cull::None;
    state.depth_compare = sp::Compare::LessEqual;
    state.depth_write = false;
    state.blend = Some(
        [sp::BlendComponent {
            src: sp::Factor::One,
            dst: sp::Factor::OneMinusSrcAlpha,
            op: sp::BlendOp::Add,
        }; 2],
    );
    Ok(Some(ProgramSpec {
        package: r.package,
        uniforms,
        textures,
        samplers: r.samplers,
        state,
        queue,
        shared: Vec::new(), skin: None,
    }))
}
