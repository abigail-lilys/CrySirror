// SPDX-License-Identifier: MPL-2.0
use super::{Engine, Geometry, Runtime, UnityMaterial, material, renderer};
use crate::{
    PPtr,
    gltf::GlbBuilder,
    native::gfx::{MeshData, Pixels},
    unity6::{Mesh6, SubMesh6},
    world6::{self, ShaderSupport, TexEnv},
};
use anyhow::{Context, Result, ensure};
use crysirror_image::ImageSurface;

pub(super) fn materials(
    e: &Engine,
    vm: &mut Runtime,
    id: i32,
) -> Result<Vec<Option<UnityMaterial>>> {
    let ids = renderer::shared_materials(e, vm, id)?;
    let mut out = Vec::with_capacity(ids.len());
    for (slot, material_id) in ids.into_iter().enumerate() {
        let Some(mid) = material_id else {
            out.push(None);
            continue;
        };
        let block = {
            let gfx = e.gfx()?;
            gfx.property_blocks.get(&(id, slot as i32)).or_else(|| gfx.property_blocks.get(&(id, -1))).cloned()
        };
        out.push(Some(draw_material(e, vm, mid, block.as_deref())?));
    }
    Ok(out)
}

pub(super) fn draw_material(e:&Engine,vm:&mut Runtime,mid:i32,block:Option<&crate::native::gfx::MaterialData>) -> Result<UnityMaterial> {
    let mut m = std::sync::Arc::unwrap_or_clone(material::material(e, vm, mid)?);
    if let Some(b) = block {
        m.colors.extend(b.colors.clone());
        m.textures.extend(b.textures.clone());
        m.floats.extend(b.floats.clone());
    }
    let name = e.world()?.obj(mid)?.name.clone();
    Ok(UnityMaterial {
        name,
        shader: m
            .shader
            .map(|s| material::shader_name(e, s))
            .transpose()?
            .unwrap_or_default(),
        floats: m.floats.into_iter().collect(),
        colors: m
            .colors
            .into_iter()
            .map(|(n, c)| (n, c.to_array()))
            .collect(),
        textures: m
            .textures
            .into_iter()
            .filter_map(|(n, t)| {
                Some((
                    n,
                    TexEnv {
                        texture: PPtr {
                            file_id: 0,
                            path_id: i64::from(t.texture?),
                        },
                        scale: t.scale.to_array(),
                        offset: t.offset.to_array(),
                    },
                ))
            })
            .collect(),
        keywords: m.keywords,
        render_queue: m.render_queue,
        ..Default::default()
    })
}

/// Encoded texture images by texture, usage and pixel revision, shared by
/// the models of all renderers (renderers share textures).
pub(super) type EncodedImages = std::collections::HashMap<String, std::sync::Arc<Vec<u8>>>;

/// How `build` stores texture images: embedded in each GLB, or registered
/// once with the host (`publish` returns the image URI) and referenced.
pub(super) struct ModelImages<'a> {
    pub encoded: &'a mut EncodedImages,
    pub revision: Option<&'a dyn Fn(i32) -> Result<u64>>,
    pub publish: Option<Publication<'a>>,
}

pub(super) struct Publication<'a> {
    // A URI is valid while a successfully submitted model still names it.
    // The weak index cannot keep a host resource alive after the last lease.
    pub uris: &'a mut std::collections::HashMap<String, std::sync::Weak<str>>,
    pub leases: &'a mut Vec<std::sync::Arc<str>>,
    pub register: &'a mut dyn FnMut(&[u8]) -> Result<String>,
}

impl<'a> ModelImages<'a> {
    pub fn embedded(encoded: &'a mut EncodedImages) -> Self {
        Self { encoded, revision: None, publish: None }
    }
}

pub(super) fn build(
    name: &str,
    data: &MeshData,
    geometry: &Geometry,
    pose: Option<&crysirror_scene::components::AnimationState>,
    mut pixels: impl FnMut(i32) -> Result<Option<Pixels>>,
    images: &mut ModelImages,
) -> Result<Option<Vec<u8>>> {
    if data.positions.is_empty() || geometry.materials.iter().all(Option::is_none) {
        return Ok(None);
    }
    let mut b = GlbBuilder::new("CrySirror Unity MeshRenderer");
    let node = b.node(name, None, [0.; 3], [0., 0., 0., 1.], [1.; 3])?;
    let mut maps = Vec::new();
    for material in &geometry.materials {
        let Some(m) = material else {
            maps.push(None);
            continue;
        };
        let mut image = |t: &TexEnv, usage: world6::TexUse| -> Result<Option<usize>> {
            let id = i32::try_from(t.texture.path_id)?;
            let key = format!("{id}:{usage:?}");
            let source = images.revision.map(|lookup| lookup(id)).transpose()?
                .map(|revision| format!("{key}:{revision}"));
            let embedded = images.publish.is_none();
            let mut encode = || -> Result<std::sync::Arc<Vec<u8>>> {
                if let Some(source) = &source
                    && let Some(png) = images.encoded.get(source)
                {
                    return Ok(png.clone());
                }
                let p = pixels(id)?.with_context(|| {
                    format!(
                        "MeshRenderer material {} requires unavailable texture {id}",
                        m.name
                    )
                })?;
                let shared = format!("{key}:{}", p.revision);
                if let Some(png) = images.encoded.get(&shared) {
                    return Ok(png.clone());
                }
                let mut img = ImageSurface {
                    width: p.width,
                    height: p.height,
                    rgba: p.rgba.to_vec(),
                };
                world6::convert_texels(&mut img, usage);
                let png = std::sync::Arc::new(crysirror_image::encode_png_quick(&img)?);
                // The host owns the published PNG. Only the embedded GLB
                // builder needs to retain a second copy for repeated use.
                if !embedded {
                    return Ok(png);
                }
                const MAX: usize = 256 << 20;
                let used = images.encoded.values().map(|p| p.capacity()).sum::<usize>();
                if used.saturating_add(png.capacity()) > MAX {
                    images.encoded.clear();
                }
                if png.capacity() <= MAX {
                    images.encoded.insert(shared, png.clone());
                }
                Ok(png)
            };
            Ok(Some(match images.publish.as_mut() {
                Some(publish) => b.image_uri(&key, || {
                    if let Some(uri) = source.as_ref().and_then(|k| publish.uris.get(k))
                        .and_then(std::sync::Weak::upgrade)
                    {
                        let name = uri.to_string();
                        publish.leases.push(uri);
                        return Ok((name, "image/png"));
                    }
                    let uri = (publish.register)(&encode()?)?;
                    if let Some(k) = &source {
                        let lease: std::sync::Arc<str> = uri.as_str().into();
                        publish.uris.insert(k.clone(), std::sync::Arc::downgrade(&lease));
                        publish.leases.push(lease);
                    }
                    Ok((uri, "image/png"))
                })?,
                // Cache the encoded image inside this GLB by both identity and usage.
                None => b.image(&key, || Ok((encode()?.to_vec(), "image/png")))?,
            }))
        };
        let (mut pbr, support) = world6::engine_material(m, &mut image)?;
        if let Some(lm) = geometry.atlas
            && !pbr.unlit && pbr.effect.is_none() && support != ShaderSupport::Skipped
        {
            if pbr.occlusion_texture.is_some() || (lm.direction.is_some() && pbr.metallic_roughness_texture.is_some()) {
                b.dropped(format!("{}: occupied atlas texture slots",m.name));
            } else {
                use super::atlas::Receiver;
                pbr.occlusion_texture = image(&Receiver::texture(lm.color), world6::TexUse::BakedRadiance)?;
                if let Some(dir) = lm.direction {
                    pbr.metallic_roughness_texture = image(&Receiver::texture(dir), world6::TexUse::BakedDirection)?;
                }
                let [sx,sy,ox,oy] = lm.st;
                pbr.effect = Some(world6::ShaderEffect::IrradianceAtlas {
                    scale:[sx,sy], offset:[ox,1.-sy-oy], directional:lm.direction.is_some()
                });
            }
        }
        maps.push(match support {
            ShaderSupport::Skipped => None,
            support => {
                if support == ShaderSupport::Approximated {
                    b.dropped(format!("approximated shader {}", m.shader));
                }
                Some(b.material(&m.name, pbr))
            }
        });
    }
    let mut mesh = Mesh6 {
        name: name.into(),
        ..Mesh6::default()
    };
    mesh.positions = data
        .positions
        .iter()
        .map(|p| geometry.residual.transform_point3(*p).to_array())
        .collect();
    let normal = geometry.residual.inverse().transpose();
    mesh.normals = data
        .normals
        .iter()
        .map(|n| normal.transform_vector3(*n).normalize_or_zero().to_array())
        .collect();
    mesh.uv[0] = data.uv[0].iter().map(|v| [v.x, v.y]).collect();
    if geometry.atlas.is_some() {
        mesh.uv[1] = if data.uv[1].is_empty() {
            mesh.uv[0].clone()
        } else {
            data.uv[1].iter().map(|v| [v.x, v.y]).collect()
        };
    }
    let (start, count) = geometry.batch.unwrap_or((0, data.submeshes.len()));
    let end = start
        .checked_add(count)
        .context("static batch range overflow")?;
    let slices = data
        .submeshes
        .get(start..end)
        .context("static batch submesh range exceeds mesh")?;
    for (offset, sub) in slices.iter().enumerate() {
        let indices = data.lod_indices(start + offset, geometry.level).context("invalid mesh LOD interval")?;
        if sub.topology == 0 {
            ensure!(
                indices.len().is_multiple_of(3)
                    && indices.iter().all(|i| i
                        .checked_add(sub.base_vertex)
                        .is_some_and(|v| (v as usize) < mesh.positions.len())),
                "mesh {name}: invalid triangle index"
            );
        }
        mesh.submeshes.push(SubMesh6 {
            first_index: u32::try_from(mesh.indices.len())?,
            index_count: u32::try_from(indices.len())?,
            topology: sub.topology,
            base_vertex: sub.base_vertex,
        });
        mesh.indices.extend_from_slice(indices);
    }
    let index = match &geometry.rig {
        Some(rig) => super::skin::add_mesh(
            &mut b,
            node,
            &mut mesh,
            &maps,
            rig,
            data.skin.as_deref().context("missing mesh skin")?,
            pose.context("missing renderer pose")?,
        )?,
        None => b.mesh6(node, &mesh, 0..mesh.submeshes.len(), &maps)?,
    };
    if index.is_none() {
        return Ok(None);
    }
    Ok(Some(b.finish()?))
}

// Program draws own the visible material. Its depth-only companion needs
// the same alpha test, UV transform and culling, but no lighting maps.
pub(super) fn shadow_inputs(m: &mut UnityMaterial) -> Result<()> {
    let (pbr, _) = world6::engine_material(m, &mut |_, _| Ok(None))?;
    if pbr.alpha_mode == crysirror_asset::pbr::AlphaMode::Opaque {
        m.textures.clear();
    } else {
        m.textures.retain(|name, _| matches!(name.as_str(),
            "_BaseMap" | "_MainTex" | "_BaseColorMap" | "_AlbedoMap"));
    }
    Ok(())
}

#[test]
fn shadow_proxy_keeps_alpha_uvs_but_not_lighting_maps() {
    let mut m = UnityMaterial { shader: "Standard".into(), ..Default::default() };
    let t = TexEnv { texture: PPtr { file_id: 0, path_id: 12 }, offset: [0.1, 0.3], scale: [2., 3.] };
    m.textures.insert("_MainTex".into(), t.clone());
    m.textures.insert("_BumpMap".into(), t.clone());
    let mut opaque = m.clone();
    shadow_inputs(&mut opaque).unwrap();
    assert!(opaque.textures.is_empty());
    m.floats.insert("_Mode".into(), 1.);
    shadow_inputs(&mut m).unwrap();
    assert_eq!(m.textures.len(), 1);
    assert_eq!(m.textures["_MainTex"], t);
}
