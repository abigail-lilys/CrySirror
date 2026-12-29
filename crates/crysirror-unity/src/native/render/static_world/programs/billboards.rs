// SPDX-License-Identifier: MPL-2.0
//! Bind CPU particle streams to the same translated forward passes as meshes.
//! The package holds the immutable input layout. The host streams live vertices.
use super::*;
use crate::native::gfx::{MeshData, SubMesh};
use crysirror_core::{service::HostServices, state::ClientId};
use crysirror_dotnet::clr::Runtime;
use crysirror_vfx::{BillboardChannel as Channel, BillboardProgram};

fn channel(name: &str, index: u32) -> Result<Channel> {
    match (name.to_ascii_uppercase().as_str(), index) {
        ("POSITION", 0) => Ok(Channel::Position),
        ("COLOR", 0) => Ok(Channel::Color),
        ("NORMAL", 0) => Ok(Channel::Normal),
        ("TEXCOORD", 0) => Ok(Channel::Uv),
        ("TEXCOORD", 1) => Ok(Channel::NextUvBlend),
        _ => bail!("unsupported particle vertex input {name}{index}"),
    }
}

fn stream_layout(vertex: &Translation) -> Result<Vec<Channel>> {
    let channels = vertex
        .inputs
        .iter()
        .filter(|io| io.location.is_some())
        .map(|io| channel(&io.element.semantic, io.element.index))
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        channels.contains(&Channel::Position) && channels.len() <= 8,
        "particle stream layout"
    );
    Ok(channels)
}

pub(crate) fn draw_particles(
    programs: &mut Programs,
    e: &Engine,
    vm: &mut Runtime,
    host: &mut dyn HostServices,
    client: ClientId,
    frame: &Frame,
    renderer: i32,
    entity: u32,
) -> Result<Option<(BillboardProgram, ProgramSpec)>> {
    let fields = props::component_fields(e, renderer)?.0;
    if !matches!(fields.int("m_RenderMode").unwrap_or(0), 0 | 1) {
        return Ok(None);
    }
    let Some(id) = crate::native::bind::renderer::shared_materials(e, vm, renderer)?
        .into_iter()
        .next()
        .flatten()
    else {
        return Ok(None);
    };
    let base = material::material(e, vm, id)?;
    if base.shader.is_none() {
        return Ok(None);
    }
    let mut m = (*base).clone();
    {
        let gfx = e.gfx()?;
        if let Some(block) = gfx
            .property_blocks
            .get(&(renderer, 0))
            .or_else(|| gfx.property_blocks.get(&(renderer, -1)))
        {
            m.colors.extend(block.colors.clone());
            m.textures.extend(block.textures.clone());
            m.floats.extend(block.floats.clone());
            m.arrays.extend(block.arrays.clone());
            m.matrices.extend(block.matrices.clone());
        }
    }
    if frame.soft_particles {
        m.keywords.push("SOFTPARTICLES_ON".into());
    }
    // All particle positions are expanded to world space before entering
    // the vertex shader. Three coincident vertices produce no fallback pixels.
    let mesh = MeshData {
        positions: vec![Vec3::ZERO; 3],
        submeshes: vec![SubMesh {
            base_vertex: 0,
            topology: 0,
            indices: vec![0, 1, 2],
        }],
        ..Default::default()
    };
    let m = Arc::new(m);
    let Some(r) = resolve(
        programs,
        e,
        host,
        client,
        frame,
        &m,
        &mesh,
        i32::MIN,
        (0, 0),
        false,
        false,
        PassChoice::Forward,
        Default::default(),
    )?
    else {
        return Ok(None);
    };
    let channels = stream_layout(&r.translated.vertex)?;
    ensure!(
        !r.textures.iter().any(|t| t.scene.is_some()) || r.queue > 2500,
        "scene textures require a transparent particle pass"
    );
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
    Ok(Some((
        BillboardProgram {
            entity,
            channels,
            mirror_x: true,
            velocity_stretch: None,
        },
        ProgramSpec {
            package: r.package,
            uniforms,
            textures: r.textures,
            samplers: r.samplers,
            queue: r.queue,
            state: r.state,
            shared: Vec::new(), skin: None,
        },
    )))
}
#[test]
fn billboard_signature_rejects_unknown_semantics() {
    assert_eq!(channel("COLOR", 0).unwrap(), Channel::Color);
    assert_eq!(channel("texcoord", 1).unwrap(), Channel::NextUvBlend);
    assert!(channel("TEXCOORD", 2).is_err());
    assert!(channel("BLENDWEIGHT", 0).is_err());
}

#[test]
fn billboard_signature_links_translated_shader_stages() -> Result<()> {
    use crysirror_dxbc::{ComponentType, SigElement, decode::decode};
    let element = |semantic: &str, index, register| SigElement {
        semantic: semantic.to_string(),
        index,
        register,
        system_value: match semantic {
            "SV_Position" => 1,
            "SV_Target" => 64,
            _ => 0,
        },
        component: ComponentType::Float,
        mask: 15,
        used: 15,
        stream: 0,
    };
    let tokens = |mut words: Vec<u32>| {
        words[1] = words.len() as u32;
        decode(
            &words
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>(),
        )
    };
    // Authored SM4 MOV oN, vN instructions. Keep the two UV channels
    // non-adjacent to catch accidental sorting by semantic or location.
    let mut words = vec![0x10040, 0];
    for register in 0..4 {
        words.extend([0x05000036, 0x001020f2, register, 0x00101e46, register]);
    }
    words.push(0x0100003e);
    let inputs = vec![
        element("POSITION", 0, 0),
        element("TEXCOORD", 1, 1),
        element("COLOR", 0, 2),
        element("TEXCOORD", 0, 3),
    ];
    let mut outputs = inputs.clone();
    outputs[0] = element("SV_Position", 0, 0);
    let pixel = Shader {
        inputs: outputs[1..].to_vec(),
        outputs: vec![element("SV_Target", 0, 0)],
        // MAD o0, v2, v3, v1
        program: tokens(vec![
            0x40, 0, 0x09000032, 0x001020f2, 0, 0x00101e46, 2, 0x00101e46, 3, 0x00101e46, 1,
            0x0100003e,
        ])?,
    };
    let vertex = Shader {
        inputs,
        outputs,
        program: tokens(words)?,
    };
    assert!(Linkage::unlinked(&vertex.outputs, &pixel.inputs).is_empty());
    let varying = Linkage::varyings(&vertex.outputs, &pixel.inputs);
    let vs = vertex.to_wgsl(
        0,
        &Linkage {
            outputs: varying.clone(),
            reversed_depth: true,
            ..Default::default()
        },
    )?;
    let fs = pixel.to_wgsl(
        1,
        &Linkage {
            inputs: varying,
            ..Default::default()
        },
    )?;
    assert_eq!(
        stream_layout(&vs)?,
        [
            Channel::Position,
            Channel::NextUvBlend,
            Channel::Color,
            Channel::Uv
        ]
    );
    for stage in [vs, fs] {
        let module = naga::front::wgsl::parse_str(&stage.wgsl)?;
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)?;
    }
    Ok(())
}
