// SPDX-License-Identifier: MPL-2.0
//! Linux x64 6000.7.0f1, ParticleSystemRenderer. The player packs the
//! vertex stream into a single-channel float texture, including the raw
//! Color32 word. Indices are numeric floats. See 10e1070, 10e0513,
//! 10e1b60 and the trail path at 114ceae. Work in Unity coordinates.
use super::*;
use crate::native::{
    bind::{material, mesh},
    gfx::MeshData,
};
use glam::{Mat4, Vec3, Vec4};

const RENDERER: &str = "UnityEngine.ParticleSystemRenderer";
const PER_VERTEX: i32 = 4;
const PARTICLE_IDS: i32 = 16;

struct Plane {
    words: Vec<f32>,
    stride: usize,
    channels: usize,
    quantum: usize,
    alignment: usize,
}
impl Plane {
    // 10e05a0 rounds the capacity up *before* estimating square
    // dimensions. Width is a multiple of the stream stride.
    fn shape(&self, previous: Option<(i32, i32)>) -> R<[usize; 2]> {
        if self.stride == 0
            || self.channels == 0
            || self.words.len() % (self.stride * self.channels) != 0
        {
            return Err(host("invalid particle texture stride"));
        }
        let n = self.words.len() / (self.stride * self.channels);
        let alignment = self.alignment;
        let required = n.next_multiple_of(alignment);
        if let Some((w, h)) = previous
            && w > 0
            && h > 0
            && w as usize / self.stride * h as usize >= required
        {
            return Ok([w as usize, h as usize]);
        }
        let pixels = required.next_multiple_of(self.quantum) * self.stride;
        let w = (((pixels as f32).sqrt() + 1.) as usize).next_multiple_of(self.stride);
        // The player adds the preceding float below 1.0 before truncation.
        // For an exact 32 rows this rounds up to 33 (10e0734–10e0757).
        let h = (pixels as f32 / w as f32 + f32::from_bits(0x3f7fffff)) as usize;
        if !(1..=16384).contains(&w)
            || !(1..=16384).contains(&h)
            || w * h * self.channels * 4 > crysirror_image::MAX_DECODED_BYTES as usize
        {
            return Err(host("particle texture exceeds size limit"));
        }
        Ok([w, h])
    }

    fn publish(self, e: &Engine, vm: &mut Runtime, previous: &Value) -> R<Value> {
        if self.words.is_empty() {
            return Ok(previous.clone());
        }
        let previous_id = if previous.is_null() {
            None
        } else {
            Some(e.world()?.id(previous)?)
        };
        let size = self.shape(
            previous_id
                .map(|id| material::texture_size(e, id))
                .transpose()?,
        )?;
        let bytes = size[0]
            .checked_mul(size[1])
            .and_then(|x| x.checked_mul(4 * self.channels))
            .filter(|n| *n <= crysirror_image::MAX_DECODED_BYTES as usize)
            .ok_or_else(|| host("particle texture allocation limit"))?;
        let mut raw = vec![0u8; bytes];
        for (dst, word) in raw.chunks_exact_mut(4).zip(self.words) {
            dst.copy_from_slice(&word.to_le_bytes());
        }
        material::float_plane::publish(
            e,
            vm,
            previous,
            size,
            if self.channels == 2 { 19 } else { 18 },
            raw,
        )
    }
}

#[derive(Default)]
struct Baked {
    vertices: Vec<f32>,
    indices: Vec<f32>,
    stride: usize,
    count: usize,
}
struct Vertex {
    point: Vec3,
    normal: Vec3,
    tangent: Vec4,
    color: [f32; 4],
    uv: [f32; 2],
    center: Vec3,
    index: usize,
    corner: usize,
}
impl Baked {
    fn billboard_indices(&mut self, base: usize, i: usize, include: bool) {
        self.triangle_indices(
            if include {
                [0, 1, 2, 2, 3, 0]
            } else {
                [0, 1, 2, 0, 2, 3]
            },
            base,
            i,
            include,
        );
    }
    fn vertex(&mut self, streams: &[i32], v: Vertex, p: Option<&crysirror_vfx::Particle>) -> R<()> {
        let start = self.vertices.len();
        let dst = &mut self.vertices;
        for &stream in streams {
            match stream {
                0 => dst.extend(v.point.to_array()),
                1 => dst.extend(v.normal.to_array()),
                2 => dst.extend(v.tangent.to_array()),
                3 => dst.push(f32::from_le_bytes(
                    v.color.map(|c| (c * 255.).round() as u8),
                )),
                4 => dst.extend(v.uv),
                10 => dst.extend(v.center.to_array()),
                11 => dst.push(v.corner as f32),
                12..=14 | 15 | 16 | 19..=22 => {
                    let p = p.ok_or_else(|| host("particle attribute needs a live owner"))?;
                    match stream {
                        12 => dst.push(p.size[0]),
                        13 => dst.extend(p.size),
                        14 => dst.extend([p.size[0], p.size[1], p.size[0]]),
                        15 => dst.push(-p.rotation),
                        16 => dst.extend([0., 0., -p.rotation]),
                        19 => dst.extend(crate::gltf::mirror_point(p.velocity)),
                        20 => dst.push(Vec3::from(p.velocity).length()),
                        21 => dst.push(p.age / p.lifetime),
                        _ => dst.push(p.lifetime.recip()),
                    }
                }
                46 => dst.push(v.index as f32),
                _ => {
                    return Err(host(format!(
                        "unsupported baked particle vertex stream {stream}"
                    )));
                }
            }
        }
        self.stride = dst.len() - start;
        if self.stride == 0 || dst.len() > crysirror_image::MAX_DECODED_BYTES as usize / 4 {
            return Err(host("invalid baked particle stream size"));
        }
        Ok(())
    }
    fn triangle_indices(
        &mut self,
        indices: impl IntoIterator<Item = u32>,
        base: usize,
        particle: usize,
        include: bool,
    ) {
        for v in indices {
            self.indices.push(if include {
                v as f32
            } else {
                (v as usize + base) as f32
            });
            if include {
                self.indices.push(particle as f32);
            }
            self.count += 1;
        }
    }
}

fn streams(fields: &Fields, trail: bool) -> Vec<i32> {
    match fields.get(if trail {
        "m_TrailVertexStreams"
    } else {
        "m_VertexStreams"
    }) {
        Some(managed::Value::Bytes(b)) if !b.is_empty() => b.iter().map(|&n| n.into()).collect(),
        Some(managed::Value::Array(a)) if !a.is_empty() => a
            .iter()
            .filter_map(|v| props::num(Some(v)).map(|n| n as i32))
            .collect(),
        _ => vec![0, 1, 3, 4],
    }
}

fn trails(data: MeshData, streams: &[i32], per_vertex: bool, face: Vec3) -> R<Baked> {
    let mut b = Baked::default();
    for (i, &pos) in data.positions.iter().enumerate() {
        if !per_vertex && i % 2 != 0 {
            continue;
        }
        let center = 0.5 * (pos + data.positions[i ^ 1]);
        let uv = data.uv[0][i];
        b.vertex(
            streams,
            Vertex {
                point: if per_vertex { pos } else { center },
                normal: data.normals.get(i).copied().unwrap_or(-face),
                tangent: data.tangents.get(i).copied().unwrap_or(Vec4::X),
                color: data.colors[i],
                uv: [uv.x, uv.y],
                center,
                index: i / 2,
                corner: i % 2,
            },
            None,
        )?;
    }
    for sub in data.submeshes {
        b.triangle_indices(sub.indices, 0, 0, false);
    }
    Ok(b)
}

fn particles(
    e: &Engine,
    vm: &mut Runtime,
    ps: i32,
    renderer: i32,
    world: Mat4,
    rotation: glam::Quat,
    options: i32,
) -> R<Baked> {
    let fields = props::component_fields(e, renderer)?.0;
    let streams = streams(&fields, false);
    let per_vertex = options & PER_VERTEX != 0;
    let include = options & PARTICLE_IDS != 0;
    let frame = published_frame(e, ps)?;
    let rows = live(e, ps)?;
    let mode = fields.int("m_RenderMode").unwrap_or(0);
    let model = if mode == 4 {
        let mesh = props::get_object(e, vm, renderer, "m_Mesh")?;
        let id = e.world()?.id(&mesh)?;
        Some(mesh::mesh(e, id)?)
    } else {
        None
    };
    let mut transform = if options & 1 != 0 {
        world
    } else {
        Mat4::IDENTITY
    };
    transform.w_axis = if options & 2 != 0 {
        world.w_axis
    } else {
        Vec4::W
    };
    let inv = world.inverse();
    let mut b = Baked::default();
    for (i, p) in rows.iter().enumerate() {
        let pos = frame
            .as_ref()
            .map_or(Vec3::from(crate::gltf::mirror_point(p.position)), |f| {
                unity_point(f, Vec3::from(p.position), true)
            });
        let local = if frame.as_ref().is_some_and(|f| !f.local) {
            inv.transform_point3(pos)
        } else {
            pos
        };
        let center = transform.transform_point3(local);
        let basis = transform * Mat4::from_rotation_z(-p.rotation);
        let base = b.vertices.len() / b.stride.max(1);
        if let Some(m) = &model {
            for (corner, pt) in m.positions.iter().enumerate() {
                let normal = m.normals.get(corner).copied().unwrap_or(Vec3::ZERO);
                let uv = m.uv[0].get(corner).copied().unwrap_or_default();
                let color = Vec4::from(m.colors.get(corner).copied().unwrap_or([1.; 4]))
                    * Vec4::from(p.color);
                b.vertex(
                    &streams,
                    Vertex {
                        point: if per_vertex {
                            center + basis.transform_vector3(*pt * p.size[0])
                        } else {
                            center
                        },
                        normal: basis.transform_vector3(normal).normalize_or_zero(),
                        tangent: m.tangents.get(corner).copied().unwrap_or_default(),
                        color: color.to_array(),
                        uv: [uv.x, uv.y],
                        center,
                        index: i,
                        corner,
                    },
                    Some(p),
                )?;
                if !per_vertex {
                    break;
                }
            }
            for sub in &m.submeshes {
                b.triangle_indices(
                    sub.indices.iter().map(|v| v + sub.base_vertex),
                    base,
                    i,
                    include,
                );
            }
        } else {
            let camera = match mode {
                0 => rotation,
                2 => glam::Quat::from_rotation_x(std::f32::consts::FRAC_PI_2),
                3 => glam::Quat::from_rotation_y(
                    (rotation * Vec3::Z).x.atan2((rotation * Vec3::Z).z),
                ),
                _ => return Err(host(format!("unsupported baked render mode {mode}"))),
            };
            let orient = camera * glam::Quat::from_rotation_z(-p.rotation);
            let right = orient * Vec3::X;
            let up = orient * Vec3::Y;
            for (corner, [u, v]) in [[0., 0.], [1., 0.], [1., 1.], [0., 1.]]
                .into_iter()
                .enumerate()
            {
                let delta = right * ((u - 0.5) * p.size[0]) + up * ((v - 0.5) * p.size[1]);
                b.vertex(
                    &streams,
                    Vertex {
                        point: if per_vertex { center + delta } else { center },
                        normal: -(orient * Vec3::Z),
                        tangent: right.extend(1.),
                        color: p.color,
                        uv: [u, v],
                        center,
                        index: i,
                        corner,
                    },
                    Some(p),
                )?;
                if !per_vertex {
                    break;
                }
            }
            b.billboard_indices(base, i, include);
        }
    }
    Ok(b)
}

fn run(e: &Engine, vm: &mut Runtime, a: &[Value], trail: bool, indexed: bool) -> R<Option<Value>> {
    let cam = if indexed { 3 } else { 2 };
    let options = a[cam + 1].as_i32()?;
    let (renderer, ps, world, rotation) = {
        let w = e.world()?;
        let renderer = w.id(&a[0])?;
        let go = w.owner(renderer)?;
        let camera = w.id(&a[cam])?;
        if w.obj(camera)?.class != 20 {
            return Err(host("BakeTexture requires a Camera"));
        }
        let ps = w
            .go(go)?
            .components
            .iter()
            .copied()
            .find(|&c| {
                w.obj(c)
                    .is_ok_and(|o| o.class == crate::particles::PARTICLE_SYSTEM)
            })
            .ok_or_else(|| host("BakeTexture renderer has no ParticleSystem"))?;
        (
            renderer,
            ps,
            w.world_matrix(w.transform_of(go)?)?,
            w.world_rotation(w.transform_of(w.owner(camera)?)?)?,
        )
    };
    let per_vertex = options & PER_VERTEX != 0;
    let baked = if trail {
        let face = rotation * Vec3::Z;
        let data = trails::baked_mesh(e, vm, ps, world, face, options)?;
        trails(
            data,
            &streams(&props::component_fields(e, renderer)?.0, true),
            per_vertex,
            face,
        )?
    } else {
        particles(e, vm, ps, renderer, world, rotation, options)?
    };
    let alignment = if !trail && per_vertex { 16 } else { 4 };
    let vertex = Plane {
        words: baked.vertices,
        stride: baked.stride,
        channels: 1,
        quantum: 64,
        alignment,
    }
    .publish(e, vm, &a[1])?;
    let _root = if vertex.is_null() {
        None
    } else {
        Some(vm.root(vertex.as_object()?)?)
    };
    let output = if indexed {
        let indices = Plane {
            words: baked.indices,
            stride: 1,
            channels: if !trail && options & PARTICLE_IDS != 0 {
                2
            } else {
                1
            },
            quantum: if trail { 256 } else { 128 },
            alignment,
        }
        .publish(e, vm, &a[2])?;
        let ty = e.managed_type(vm, "UnityEngine.ParticleSystemRenderer+BakeTextureOutput")?;
        let Value::Struct(mut pair) = vm.default_value(&ty)? else {
            return Err(host("invalid BakeTextureOutput"));
        };
        set_struct_field(vm, &mut pair, &ty, "vertices", vertex)?;
        set_struct_field(vm, &mut pair, &ty, "indices", indices)?;
        Value::Struct(pair)
    } else {
        vertex
    };
    put(vm, &a[cam + 2], Value::I32(baked.count as i32))?;
    Ok(Some(output))
}

pub(super) fn install(vm: &mut Runtime, e: &Shared) {
    let Ok(ty) = e.managed_type(vm, RENDERER) else {
        return;
    };
    for (name, trail, indexed) in [
        ("BakeTextureInternal", false, true),
        ("BakeTextureNoIndicesInternal", false, false),
        ("BakeTrailsTextureInternal", true, true),
    ] {
        let arity = if indexed { 5 } else { 4 };
        if vm.find_method(ty.assembly, RENDERER, name, arity).is_ok() {
            on(vm, e, RENDERER, &[name], arity, false, move |e, vm, a| {
                run(e, vm, a, trail, indexed)
            });
        }
    }
}

#[test]
fn plane_stride_and_index_modes() -> R<()> {
    let p = Plane {
        words: vec![0.; 12],
        stride: 3,
        channels: 1,
        quantum: 64,
        alignment: 16,
    };
    assert_eq!(p.shape(None)?, [15, 13]);
    assert_eq!(p.shape(Some((32, 16)))?, [32, 16]);
    assert_eq!(p.shape(Some((4, 3)))?, [15, 13]);
    let mut b = Baked::default();
    b.triangle_indices([0, 1, 2], 4, 1, false);
    assert_eq!(b.indices, [4., 5., 6.]);
    b.indices.clear();
    b.triangle_indices([0, 1, 2], 4, 1, true);
    assert_eq!(b.indices, [0., 1., 1., 1., 2., 1.]);
    Ok(())
}

#[cfg(test)]
pub(super) fn test_original(
    e: &Engine,
    vm: &mut Runtime,
    renderer: &TypeHandle,
    rid: i32,
    this: &Value,
    camera: &Value,
    mesh_id: i32,
) -> anyhow::Result<()> {
    use crate::native::math::deref;
    use crysirror_dotnet::clr::{MethodHandle, value::ManagedByRef};
    let tex = e.managed_type(vm, "UnityEngine.Texture2D")?;
    let outputs = vm.new_array(tex.clone(), vec![Value::Null; 2])?;
    let _root = vm.root(outputs)?;
    let byref = |index| {
        Value::ByRef(ManagedByRef::ArrayElement {
            array: outputs,
            index,
        })
    };
    let args = [
        this.clone(),
        byref(0),
        byref(1),
        camera.clone(),
        Value::I32(4),
    ];
    props::update_fields(e, rid, |f| {
        for k in ["m_VertexStreams", "m_TrailVertexStreams"] {
            props::set_field(f, k, managed::Value::Bytes(vec![0]));
        }
    })?;
    let both = vm.find_method(renderer.assembly, RENDERER, "BakeTexture", 4)?;
    assert_eq!(vm.invoke(both.clone(), &args)?.unwrap().as_i32()?, 6);
    let id = |vm: &Runtime, i| -> R<i32> {
        let v = deref(vm, &byref(i))?;
        e.world()?.id(&v)
    };
    let vertex = id(vm, 0)?;
    let index = id(vm, 1)?;
    assert_ne!(vertex, index);
    let read = |id, n| -> R<Vec<f32>> {
        Ok(material::raw_texels(e, id)?
            .chunks_exact(4)
            .take(n)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect())
    };
    assert_eq!(material::texture_size(e, vertex)?, (15, 13));
    assert_eq!(read(vertex, 6)?, [1., -1., 0., 3., -1., 0.]);
    assert_eq!(read(index, 6)?, [0., 1., 2., 0., 2., 3.]);
    let get = vm.find_method(tex.assembly, "UnityEngine.Texture2D", "GetPixel", 2)?;
    let v = deref(vm, &byref(0))?;
    for (x, expected) in [(1, -1.), (3, 3.)] {
        let col = vm
            .invoke(get.clone(), &[v.clone(), Value::I32(x), Value::I32(0)])?
            .unwrap();
        assert_eq!(
            f32_arg(&crate::native::bind::physics::member(vm, &col, "r")?)?,
            expected
        );
    }
    let single = {
        let asm = vm.assembly(renderer.assembly)?;
        let tok = asm
            .type_def(renderer.token)?
            .methods
            .iter()
            .copied()
            .find(|&m| {
                asm.method(m).is_ok_and(|d| {
                    d.name == "BakeTexture"
                        && d.signature.params.len() == 3
                        && !matches!(d.signature.params[1], TypeSig::ByRef(_))
                })
            })
            .unwrap();
        MethodHandle::new(renderer.assembly, tok)
    };
    assert_eq!(
        vm.invoke(
            single,
            &[this.clone(), byref(0), camera.clone(), Value::I32(8)]
        )?
        .unwrap()
        .as_i32()?,
        6
    );
    assert_eq!(id(vm, 0)?, vertex);
    assert_eq!(read(vertex, 3)?, [2., 0., 0.]);
    let mut args = args;
    args[4] = Value::I32(4 | 16);
    put(vm, &byref(1), Value::Null)?;
    assert_eq!(vm.invoke(both, &args)?.unwrap().as_i32()?, 6);
    let pair = id(vm, 1)?;
    assert_eq!(props::get_num(e, pair, "m_TextureFormat", 0.)?, 19.);
    assert_eq!(
        read(pair, 12)?,
        [0., 0., 1., 0., 2., 0., 2., 0., 3., 0., 0., 0.]
    );
    let trails = vm.find_method(renderer.assembly, RENDERER, "BakeTrailsTexture", 4)?;
    args[4] = Value::I32(4);
    put(vm, &byref(1), Value::Null)?;
    assert_eq!(vm.invoke(trails, &args)?.unwrap().as_i32()?, 12);
    // 114d160 reads the trail index buffer in order, converting u32 to f32.
    let baked = mesh::mesh(e, mesh_id)?;
    let indices = baked.submeshes[0]
        .indices
        .iter()
        .map(|&i| i as f32)
        .collect::<Vec<_>>();
    assert_eq!(read(id(vm, 1)?, 12)?, indices);
    let positions = baked
        .positions
        .iter()
        .flat_map(|p| p.to_array())
        .collect::<Vec<_>>();
    assert_eq!(read(vertex, 18)?, positions);
    assert_eq!(id(vm, 0)?, vertex);
    assert_eq!(read(vertex, 3)?[0], 2.);
    Ok(())
}

// Pure dimension arithmetic from the Linux x64 player. No player code or
// resources are bundled. Execute the original arithmetic block in the
// sandbox with a return instruction after it, before object allocation.
#[cfg(all(test, feature = "il2cpp-guest"))]
#[test]
#[ignore = "requires original Linux x64 6000.7.0f1 UnityPlayer.so"]
fn original_texture_dimensions() -> Result<(), Box<dyn std::error::Error>> {
    use crysirror_guest_x64::{Files, Machine, Stat};
    use std::{fs, sync::Arc};
    struct Empty;
    impl Files for Empty {
        fn read(&self, _: &str) -> Option<Arc<Vec<u8>>> {
            None
        }
        fn stat(&self, _: &str) -> Option<Stat> {
            None
        }
    }

    let bytes = fs::read(std::env::var("UNITY_PARTICLE_LINUX")?)?;
    let mut m = Machine::new(Box::new(Empty), false)?;
    let base = 0x180000000u64;
    assert!(bytes.len() >= 0x10e0bc2 && bytes.starts_with(b"\x7fELF"));
    m.map(base + 0x1bd000, 0x2000)?;
    m.write(base + 0x1bd000, &bytes[0x1bd000..0x1bf000])?;
    m.map(base + 0x10e0000, 4096)?;
    let start = base + 0x10e06db;
    m.write(start, &bytes[0x10df6db..0x10df75c])?;
    m.write(base + 0x10e075c, &[0xc3])?;
    m.executable(base + 0x10e0000, 4096)?;
    m.start()?;
    m.map(base + 0x10e1000, 4096)?;
    for (from, to) in [(0x10e18e9, 0x10e190e), (0x10e1b74, 0x10e1bc2)] {
        m.write(base + from as u64, &bytes[from - 0x1000..to - 0x1000])?;
        m.write(base + to as u64, &[0xc3])?;
    }
    m.executable(base + 0x10e1000, 4096)?;
    let dst = m.alloc(64)?;
    for index in [0, 1, 2, 7, 17, 4097] {
        let mut plain = m.begin_call(base + 0x10e18e9, &[])?;
        m.set(0, index * 4);
        m.set(13, dst);
        m.resume_call(&mut plain)?;
        m.end_call(plain);
        let mut reference = Baked::default();
        reference.billboard_indices(index as usize * 4, index as usize, false);
        for (j, v) in reference.indices.into_iter().enumerate() {
            assert_eq!(m.r32(dst + j as u64 * 4)? as f32, v);
        }
        let mut pair = m.begin_call(base + 0x10e1b74, &[dst])?;
        m.set(6, index);
        m.resume_call(&mut pair)?;
        m.end_call(pair);
        let mut reference = Baked::default();
        reference.billboard_indices(index as usize * 4, index as usize, true);
        for (j, v) in reference.indices.into_iter().enumerate() {
            assert_eq!(m.r32(dst + j as u64 * 4)?, v.to_bits());
        }
    }

    for q in [64u64, 128, 256] {
        for n in [4u64, 16, 64, 68, 100, 128, 136, 4096] {
            for stride in [1, 3, 4, 9, 12, 15] {
                let mut frame = m.begin_call(start, &[])?;
                m.set(12, q);
                m.set(13, n);
                m.set(15, stride);
                m.resume_call(&mut frame)?;
                let (w, h) = (m.reg(12), m.reg(15));
                m.end_call(frame);
                let plane = Plane {
                    words: vec![0.; (n * stride) as usize],
                    stride: stride as usize,
                    channels: 1,
                    quantum: q as usize,
                    alignment: 4,
                };
                assert_eq!(
                    [w as usize, h as usize],
                    plane.shape(None)?,
                    "{n} {stride} {q}"
                );
            }
        }
    }

    Ok(())
}
