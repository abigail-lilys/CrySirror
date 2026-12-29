// SPDX-License-Identifier: MPL-2.0
//! Camera background passes use the same DXBC linkage and asset ownership
//! as mesh draws. The camera translation cancels; only orientation matters.
pub(crate) mod ambient;
mod clouds;
use super::*;
use crate::native::{
    gfx::{MeshData, SubMesh},
    render::skybox::Submission,
};
use crysirror_core::{service::HostServices, state::ClientId};
use sp::cube::{Compression, Cube};

impl Programs {
    pub(super) fn volume(
        &mut self,
        e: &Engine,
        host: &mut dyn HostServices,
        client: ClientId,
        id: i32,
    ) -> Result<Upload> {
        self.requested_images.insert(id);
        let revision = u64::from(e.gfx()?.texture_updates.get(&id).copied().unwrap_or(0));
        if let Some((rev, path)) = self.textures.get(&id)
            && *rev == revision
        {
            return Ok(Upload::Ready(path.clone()));
        }
        let glb = if let Some(v) = e.gfx()?.volumes.get(&id) {
            let (extent, _) = v.published_level(0).context("unpublished Texture3D")?;
            let levels = (0..32)
                .take_while(|i| v.published_level(*i).is_some())
                .count() as u32;
            let desc = sp::volume::Volume {
                extent: [
                    extent[0].try_into()?,
                    extent[1].try_into()?,
                    extent[2].try_into()?,
                ],
                levels,
            };
            let len = desc.byte_len()?;
            if !self.reserve(len as u64) {
                return Ok(Upload::Later);
            }
            let mut data = Vec::new();
            data.try_reserve_exact(len)?;
            for i in 0..levels {
                let (_, px) = v
                    .published_level(i as i32)
                    .context("missing Texture3D mip")?;
                data.extend_from_slice(bytemuck::cast_slice(px.as_slice()));
            }
            desc.encode(&data)?
        } else {
            let (desc, fmt, file, stream) = props::with_fields(e, id, |f, file| -> Result<_> {
                let dim = |key| -> Result<u32> {
                    Ok(f.int(key).context("missing volume dimension")?.try_into()?)
                };
                let desc = sp::volume::Volume {
                    extent: [dim("m_Width")?, dim("m_Height")?, dim("m_Depth")?],
                    levels: dim("m_MipCount")?,
                };
                let fmt = dim("m_Format")?;
                ensure!(matches!(fmt, 4 | 5), "unsupported volume format {fmt}");
                let stream = if let Some(s) = f
                    .fields("m_StreamData")
                    .filter(|s| s.int("size").unwrap_or(0) > 0)
                {
                    ensure!(
                        s.int("size") == Some(desc.byte_len()? as i64),
                        "invalid volume stream length"
                    );
                    Some((
                        s.string("path").context("volume stream")?.to_owned(),
                        u64::try_from(s.int("offset").context("volume offset")?)?,
                    ))
                } else {
                    None
                };
                Ok((desc, fmt, file, stream))
            })??;
            let len = desc.byte_len()?;
            if !self.reserve(len as u64) {
                return Ok(Upload::Later);
            }
            let mut raw = Source::Asset(file, stream).bytes(e, id, 0, len)?;
            if fmt == 5 {
                for texel in raw.chunks_exact_mut(4) {
                    texel.rotate_left(1);
                }
            }
            desc.encode(&raw)?
        };
        self.publish_texture(host, client, id, revision, &glb)
    }

    /// Preserve a face chain while a pass is being assembled over multiple
    /// frames, or while a cached mesh still draws it. Evict inactive bindings
    /// together with the generated asset so a later scene can upload again.
    pub(crate) fn release_unused_cubes(
        &mut self,
        host: &mut dyn HostServices,
        client: ClientId,
        active: &std::collections::BTreeMap<u32, ProgramSpec>,
    ) -> Result<()> {
        use crysirror_core::path::{Mount, VfsPath};
        if self.cubes.is_empty() {
            return Ok(());
        }
        let unused: Vec<_> = self
            .cubes
            .iter()
            .filter_map(|(&id, path)| {
                (!self.cube_requests.contains(&id)
                    && !active
                        .values()
                        .any(|d| d.textures.iter().any(|t| t.image.as_ref() == Some(path))))
                .then_some(id)
            })
            .collect();
        for id in unused {
            let path = &self.cubes[&id];
            host.release_model(client, &VfsPath::new(Mount::Asset, path)?)?;
            self.draws
                .0
                .retain(|_, v| !v.textures.iter().any(|t| t.image.as_ref() == Some(path)));
            self.cubes.remove(&id);
            self.cube_versions.remove(&id);
        }
        Ok(())
    }

    pub(super) fn cube(
        &mut self,
        e: &Engine,
        host: &mut dyn HostServices,
        client: ClientId,
        id: i32,
    ) -> Result<Upload> {
        self.cube_requests.insert(id);
        let version = e.gfx()?.texture_updates.get(&id).copied().unwrap_or(0);
        if self.cube_versions.get(&id) == Some(&version)
            && let Some(path) = self.cubes.get(&id)
        {
            return Ok(Upload::Ready(path.clone()));
        }
        let (cube, source) = cube_source(e, id)?;
        let len = cube.byte_len()?;
        if !self.reserve(len as u64) {
            return Ok(Upload::Later);
        }
        static PACKED_CUBES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let glb = match source {
            source @ Source::Asset(..)
                if cfg!(any(target_os = "macos", target_os = "windows", target_os = "linux"))
                    && len >= 8 << 20
                    // Both large authored title skies use BC1. Keep their
                    // original blocks and complete face/mip chain.
                    && cube.format == Compression::Bc1
                    && *PACKED_CUBES.get_or_init(|| std::env::var_os("CRYSIRROR_UNITY_PACKED_CUBES").is_some_and(|v| v == "1")) =>
            {
                cube.encode_lossless(|offset, bytes| source.bytes(e, id, offset, bytes))?
            }
            Source::Runtime(levels) => cube.encode(&pack(&levels, cube)?)?,
            source => cube.encode(&source.bytes(e, id, 0, len)?)?,
        };
        let path = match host.upload_model(client, 0x6400_0000 | (id as u32 & 0x00ff_ffff), &glb) {
            Ok(p) => p.relative().to_owned(),
            Err(crysirror_core::Error::Limit(_)) => return Ok(Upload::Later),
            Err(err) => return Err(err.into()),
        };
        if let Some(old) = self.cubes.get(&id).filter(|old| **old != path) {
            use crysirror_core::path::{Mount, VfsPath};
            host.release_model(client, &VfsPath::new(Mount::Asset, old)?)?;
            self.draws
                .0
                .retain(|_, v| !v.textures.iter().any(|t| t.image.as_ref() == Some(old)));
        }
        self.cubes.insert(id, path.clone());
        self.cube_versions.insert(id, version);
        Ok(Upload::Ready(path))
    }
}

type Level = Arc<Vec<[u8; 4]>>;
enum Source {
    Runtime(Vec<Level>),
    Asset(Option<usize>, Option<(String, u64)>),
}
impl Source {
    fn bytes(&self, e: &Engine, id: i32, start: usize, len: usize) -> Result<Vec<u8>> {
        let Self::Asset(file, stream) = self else {
            bail!("expected serialized cube")
        };
        let mut raw = Vec::new();
        raw.try_reserve_exact(len)?;
        if let Some((path, base)) = stream {
            let offset = base.checked_add(start as u64).context("cubemap offset")?;
            let files = e.files()?;
            let reader =
                material::texture_stream(&files, *file, path).context("missing cubemap stream")?;
            ensure!(
                offset.checked_add(len as u64).context("cubemap extent")? <= reader.len()?,
                "truncated cubemap"
            );
            raw.resize(len, 0);
            crate::read_exact(reader.as_ref(), offset, &mut raw)?;
        } else {
            props::with_fields(e, id, |f, _| -> Result<()> {
                let Some(crate::managed::Value::Bytes(b)) = f.get("image data") else {
                    bail!("missing cubemap faces")
                };
                raw.extend_from_slice(
                    b.get(start..start.checked_add(len).context("cube extent")?)
                        .context("truncated cubemap")?,
                );
                Ok(())
            })??;
        }
        Ok(raw)
    }
}
fn cube_source(e: &Engine, id: i32) -> Result<(Cube, Source)> {
    if let Some(v) = e.gfx()?.volumes.get(&id) {
        let ([w, h, count], _) = v
            .published_level(0)
            .context("Cubemap.Apply has not published pixels")?;
        ensure!(w == h && count == 6, "expected one cubemap");
        let levels: Vec<_> = (0..32)
            .map_while(|i| v.published_level(i).map(|(_, p)| p))
            .collect();
        let cube = Cube {
            edge: w.try_into()?,
            levels: levels.len().try_into()?,
            format: Compression::Rgba8,
        };
        ensure!(
            cube.byte_len()? as u64 <= crysirror_core::limits::LARGE_ASSET_BYTES,
            "runtime cubemap exceeds asset limit"
        );
        return Ok((cube, Source::Runtime(levels)));
    }
    let (cube, file, stream) = props::with_fields(e, id, |fields, file| -> Result<_> {
        let edge = u32::try_from(fields.int("m_Width").context("cube width")?)?;
        ensure!(
            fields.int("m_Height") == Some(edge.into()) && fields.int("m_ImageCount") == Some(6),
            "expected six square texture faces"
        );
        let format = match fields.int("m_TextureFormat") {
            Some(4) => Compression::Rgba8,
            Some(17) => Compression::Rgba16Float,
            Some(24) => Compression::Bc6hUnsigned,
            Some(10) => Compression::Bc1,
            Some(12) => Compression::Bc3,
            Some(25) => Compression::Bc7,
            other => bail!("unsupported cubemap format {other:?}"),
        };
        let cube = Cube {
            edge,
            format,
            levels: u32::try_from(crate::unity6::mip_count(fields))?,
        };
        let len = cube.byte_len()?;
        ensure!(
            (len as u64) <= crysirror_core::limits::LARGE_ASSET_BYTES,
            "cubemap exceeds asset limit"
        );
        let stream = fields
            .fields("m_StreamData")
            .filter(|s| s.int("size").unwrap_or(0) != 0);
        if let Some(s) = stream {
            ensure!(
                s.int("size") == Some(len as i64),
                "cubemap face chain length"
            );
            let path = s.string("path").context("cubemap stream path")?.to_owned();
            let offset = u64::try_from(s.int("offset").context("cubemap stream offset")?)?;
            Ok((cube, file, Some((path, offset))))
        } else {
            let Some(crate::managed::Value::Bytes(b)) = fields.get("image data") else {
                bail!("missing cubemap faces")
            };
            ensure!(b.len() == len, "cubemap inline length");
            Ok((cube, file, None))
        }
    })??;
    Ok((cube, Source::Asset(file, stream)))
}

fn pack(levels: &[Level], cube: Cube) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(cube.byte_len()?)?;
    ensure!(levels.len() == cube.levels as usize, "cubemap levels");
    for face in 0..6 {
        for (i, pixels) in levels.iter().enumerate() {
            let edge = (cube.edge >> i) as usize;
            let size = edge * edge;
            ensure!(pixels.len() == 6 * size, "cubemap slices");
            for row in pixels[face * size..(face + 1) * size]
                .chunks_exact(edge)
                .rev()
            {
                bytes.extend_from_slice(row.as_flattened());
            }
        }
    }
    Ok(bytes)
}

#[test]
fn apply_uploads_face_major_mips_in_gpu_row_order() -> Result<()> {
    let cube = Cube {
        edge: 2,
        levels: 2,
        format: Compression::Rgba8,
    };
    let data = pack(
        &[
            Arc::new((0..24).map(|i| [i; 4]).collect()),
            Arc::new((40..46).map(|i| [i; 4]).collect()),
        ],
        cube,
    )?;
    assert_eq!(
        [data[0], data[8], data[16], data[20], data[116]],
        [2, 0, 40, 6, 45]
    );
    Ok(())
}

fn sphere(geometry: &[[Vec3; 3]]) -> MeshData {
    let positions = geometry.iter().flatten().copied().collect::<Vec<_>>();
    let mut data = MeshData::default();
    data.uv[0] = positions.iter().map(|p| p.extend(1.)).collect();
    data.submeshes.push(SubMesh {
        topology: 0,
        base_vertex: 0,
        indices: (0..positions.len() as u32).collect(),
    });
    data.positions = positions;
    data
}

// Unity names the faces by the orientation of its unfolded sky textures.
// Use the sampler in the selected pass, not an assumed pass order.
const FACES: [(&str, Vec3, Vec3); 6] = [
    ("_FrontTex", Vec3::Z, Vec3::Y),
    ("_BackTex", Vec3::NEG_Z, Vec3::Y),
    ("_LeftTex", Vec3::X, Vec3::Y),
    ("_RightTex", Vec3::NEG_X, Vec3::Y),
    ("_UpTex", Vec3::Y, Vec3::NEG_Z),
    ("_DownTex", Vec3::NEG_Y, Vec3::Z),
];

fn face_mesh(index: usize) -> MeshData {
    let (_, normal, up) = FACES[index];
    let right = up.cross(normal);
    let mut mesh = MeshData::default();
    for (x, y) in [(-1., -1.), (-1., 1.), (1., -1.), (1., 1.)] {
        mesh.positions.push(normal + right * x + up * y);
        mesh.uv[0].push(Vec4::new((x + 1.) * 0.5, (y + 1.) * 0.5, 0., 1.));
    }
    mesh.submeshes.push(SubMesh {
        topology: 0,
        base_vertex: 0,
        indices: vec![0, 1, 2, 2, 1, 3],
    });
    mesh
}

fn face_order<'a>(
    passes: impl Iterator<Item = impl Iterator<Item = &'a str>>,
) -> Result<Vec<usize>> {
    let mut seen = 0u8;
    let mut order = Vec::new();
    for pass in passes {
        let names = pass
            .filter_map(|name| FACES.iter().position(|(n, _, _)| *n == name))
            .collect::<BTreeSet<_>>();
        ensure!(names.len() == 1, "expected a unique sky face per pass");
        let index = *names.first().unwrap();
        ensure!(seen & (1 << index) == 0, "duplicate sky face");
        seen |= 1 << index;
        order.push(index);
    }
    ensure!(seen == 63, "incomplete six-sided sky");
    Ok(order)
}

// Unity uses reversed depth. A zero clip z becomes the far plane after
// translation. Preserve the original w and perspective for interpolation.
fn background_projection(mut p: Mat4) -> Mat4 {
    p.x_axis.z = 0.;
    p.y_axis.z = 0.;
    p.z_axis.z = 0.;
    p.w_axis.z = 0.;
    p
}

pub(crate) fn draw_sky(
    programs: &mut Programs,
    e: &Engine,
    vm: &mut crysirror_dotnet::clr::Runtime,
    host: &mut dyn HostServices,
    client: ClientId,
    sky: &Submission,
    screen: [f32; 2],
) -> Result<Vec<ProgramSpec>> {
    static SPHERE: std::sync::OnceLock<MeshData> = std::sync::OnceLock::new();
    static SIDES: std::sync::OnceLock<[MeshData; 6]> = std::sync::OnceLock::new();
    let m = material::material(e, vm, sky.material)?;
    let mut frame = Frame::new(e, sky.camera, screen)?;
    frame.projection = background_projection(frame.projection);
    let object = Mat4::from_translation(frame.camera);
    let mut passes = Vec::new();
    let shader = m.shader.context("sky without shader")?;
    let source = material::shader_info(e,shader).context("sky shader not available")?;
    let sub = source
        .sub_shaders
        .first()
        .context("missing sky subshader")?;
    let faces = if source.name == "Skybox/6 Sided"
        || FACES
            .iter()
            .all(|(n, _, _)| source.texture_defaults.contains_key(*n))
    {
        Some(face_order(sub.passes.iter().map(|p| {
            p.fragment
                .iter()
                .flat_map(|f| f.textures.iter().map(|t| t.name.as_str()))
        }))?)
    } else {
        None
    };
    ensure!(
        !sub.passes.is_empty()
            && sub.passes.len() <= 32
            && sub
                .passes
                .iter()
                .all(|pass| pass.kind == 0 && !pass.extra_stages),
        "unsupported sky pass layout for {}",
        source.name
    );
    for pass in 0..sub.passes.len() {
        let data = if let Some(faces) = &faces {
            &SIDES.get_or_init(|| std::array::from_fn(face_mesh))[faces[pass]]
        } else {
            SPHERE.get_or_init(|| sphere(sky.geometry))
        };
        // Mesh ID zero is reserved for the built-in camera geometry. Each
        // pass has its own vertex signature, shader pair and pipeline state.
        let Some(r) = resolve(
            programs,
            e,
            host,
            client,
            &frame,
            &m,
            data,
            0,
            (pass, 0),
            false,
            false,
            PassChoice::Sky(pass),
            Default::default(),
        )?
        else {
            // Do not display only some sides while the upload budget refills.
            return Ok(Vec::new());
        };
        let uniforms = constants(
            e,
            &r.translated,
            &frame,
            object,
            &m,
            None,
            None,
            None,
            Default::default(),
        )?;
        let mut state = r.state;
        state.depth_write = false;
        state.depth_compare = sp::Compare::LessEqual;
        passes.push(ProgramSpec {
            package: r.package,
            uniforms,
            textures: r.textures,
            samplers: r.samplers,
            state,
            queue: 1000 + pass as u16,
            shared: Vec::new(), skin: None,
        });
    }
    // The weather render target changes independently of the base sky
    // and scene assets. Charging it first on every tick can permanently
    // starve a large authored mip chain. Keep an independent bounded lane.
    let result = programs.with_volume_budget(|programs| {
        clouds::draw(
            programs, e, vm, host, client, sky.camera, &mut frame,
            1000 + passes.len() as u16,
        )
    });
    match result {
        Ok(Some(draw)) => passes.push(draw),
        Ok(None) => (),
        Err(err) => {
            let message = format!("volumetric sky: {err:#}");
            if programs.failures.insert(message.clone()) {
                e.warn(message);
            }
        }
    }
    Ok(passes)
}

#[test]
fn sky_depth_preserves_perspective_and_never_occludes_geometry() {
    let p = d3d_projection(Mat4::perspective_rh_gl(1., 1.5, 0.3, 1000.));
    for v in [Vec3::NEG_Z, Vec3::new(0.3, 0.2, -0.8)] {
        let clip = p * v.extend(1.);
        let far = background_projection(p) * v.extend(1.);
        assert_eq!((far.x, far.y, far.w), (clip.x, clip.y, clip.w));
        assert_eq!(far.w - far.z, far.w);
        assert!(clip.z > far.z);
    }
}

#[test]
fn six_sided_sky_binds_by_sampler_and_covers_each_direction_once() -> Result<()> {
    let order = [3, 0, 5, 1, 4, 2];
    let layout = |indices: &[usize]| {
        face_order(
            indices
                .iter()
                .map(|i| [FACES[*i].0, FACES[*i].0].into_iter()),
        )
    };
    assert_eq!(layout(&order)?, order);
    assert!(layout(&[0, 1, 2, 3, 4, 0]).is_err());
    assert!(layout(&order[..5]).is_err());
    let mut corners = std::collections::BTreeMap::new();
    for face in order {
        let m = face_mesh(face);
        let (p, uv) = (&m.positions, &m.uv[0]);
        let (_, look, up) = FACES[face];
        assert_eq!((p[0] + p[3]) * 0.5, look);
        assert_eq!(p[1] - p[0], 2. * up);
        assert_eq!(p[2] - p[0], 2. * up.cross(look));
        assert_eq!(uv[0], Vec4::W);
        assert_eq!(uv[3], Vec4::new(1., 1., 0., 1.));
        for v in p {
            *corners.entry(v.to_array().map(|v| v as i32)).or_insert(0) += 1;
        }
        for t in m.submeshes[0].indices.chunks_exact(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| p[i as usize]);
            assert!((b - a).cross(c - a).dot(look) < 0.);
        }
    }
    assert_eq!(corners.len(), 8);
    assert!(corners.values().all(|n| *n == 3));
    Ok(())
}
