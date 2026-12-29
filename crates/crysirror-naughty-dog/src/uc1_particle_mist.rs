// SPDX-License-Identifier: MPL-2.0
//! Retail UC1 waterfall mist material 162. Its 24-bit packed scene
//! depth and clipped volume are unrelated to the axial lightshaft.
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, fmt::Write};

fn literal(v: [f32; 4]) -> Result<String> {
    ensure!(
        v.iter().all(|f| f.is_finite()),
        "nonfinite UC1 mist constant"
    );
    Ok(format!(
        "vec4<f32>({:?},{:?},{:?},{:?})",
        v[0], v[1], v[2], v[3]
    ))
}

pub(super) fn wgsl(p: &crate::mesh::Loaded, vp: usize, fp: usize, pass: usize) -> Result<String> {
    use crate::water_program::{
        emit_rsx_vertex_ops, store_water_fp, water_fp_expression, water_fp_source,
    };
    ensure!(
        (
            p.u16(vp)?,
            p.u32(vp + 20)?,
            p.u32(fp)?,
            p.u32(fp + 20)?,
            p.u32(pass + 16)?
        ) == (72, 2, 1488, 8, 25),
        "UC1 mist 162 program extent"
    );
    let text = |at: usize| -> Result<&str> {
        let str = p.data.get(at..).context("UC1 mist constant name")?;
        let end = str
            .iter()
            .take(128)
            .position(|c| *c == 0)
            .context("UC1 mist name termination")?;
        Ok(std::str::from_utf8(&str[..end])?)
    };
    let mut s = String::from(
        r#"
struct MistVertex {
 world:mat4x4f, world_it:mat4x4f, vp:mat4x4f, eye:vec4f, sun:vec4f, direction:vec4f,
 scale:vec4f, tint:vec4f, center:vec4f, radial:vec4f, particle:vec4f, uv:vec4f, color:vec4f,
};
struct V {
 @builtin(position) pos:vec4f, @location(0) col0:vec4f,
 @location(1) t0:vec4f, @location(2) t1:vec4f,
 @location(3) t2:vec4f, @location(4) t3:vec4f,
 @location(5) t4:vec4f, @location(6) t5:vec4f, @location(7) t6:vec4f,
};
@group(0) @binding(0) var<uniform> g:MistVertex;
@vertex fn vs_main(@location(0) pos:vec3f,@location(1) uv:vec2f,@location(2) n:vec3f)->V{
 let attr0=vec4f(pos,1.); let attr1=vec4f(uv,0.,1.); let attr2=vec4f(n,0.); let attr4=g.color;
 let w=transpose(g.world); let c4=w[0]; let c5=w[1]; let c6=w[2]; let c7=w[3];
 let nmat=transpose(g.world_it); let c8=nmat[0]; let c9=nmat[1]; let c10=nmat[2]; let c11=nmat[3];
 let vp=transpose(g.vp); let c16=vp[0]; let c17=vp[1]; let c18=vp[2]; let c19=vp[3];
 let c20=g.eye; let c467=g.sun; let c466=g.direction; let c465=g.scale; let c464=g.tint;
 let c463=g.center; let c462=g.radial; let c461=g.particle; let c460=g.uv;
 var r:array<vec4f,64>; var o:array<vec4f,16>;
"#,
    );
    for (i, (slot, class, width, semantic)) in [
        (4, 0, 64, "g_mWorld"),
        (8, 0, 64, "g_mWorldIT"),
        (16, 0, 64, "g_mVP"),
        (20, 0, 16, "g_vCameraPosition"),
        (467, 0, 16, "g_leGameLightDatabase.dirLightArray[0].color"),
        (
            466,
            0,
            16,
            "g_leGameLightDatabase.dirLightArray[0].directionVector",
        ),
        (465, 0, 12, "g_particleLightScale"),
        (464, 0, 12, "g_particleTint"),
        (463, 1, 16, "center"),
        (462, 1, 16, "radialLength"),
        (461, 1, 16, "particleVars1"),
        (460, 1, 16, "uv0params"),
        (459, 2, 4, "g_fTileUV"),
        (458, 2, 4, "g_fDepthBlend"),
    ]
    .into_iter()
    .enumerate()
    {
        let row = pass + 0x40 + 16 * i;
        ensure!(
            (p.u16(row)?, p.u16(row + 4)?, p.u16(row + 6)?) == (slot, width, class)
                && text(p.ptr(row + if class == 1 { 8 } else { 12 })?)? == semantic,
            "UC1 mist VP binding {i}"
        );
        if class == 2 {
            writeln!(
                s,
                "let c{slot}={};",
                literal([p.f32(p.ptr(row + 8)?)?, 0., 0., 0.])?
            )?;
        }
    }
    let vp_constants = (vp + 24 + 8 + 15) & !15;
    for (i, slot) in [457, 456].into_iter().enumerate() {
        ensure!(p.u32(vp + 24 + i * 4)? == slot, "UC1 mist VP inline slot");
        let at = vp_constants + 16 * i;
        writeln!(
            s,
            "let c{slot}={};",
            literal([p.f32(at)?, p.f32(at + 4)?, p.f32(at + 8)?, p.f32(at + 12)?])?
        )?;
    }
    emit_rsx_vertex_ops(p, vp + p.u32(vp + 16)? as usize, 72, &mut s, |a| {
        ensure!(matches!(a, 0 | 1 | 2 | 4), "UC1 mist vertex input {a}");
        Ok(format!("attr{a}"))
    })?;
    s.push_str("return V(o[0],o[1],o[7],o[8],o[9],o[10],o[11],o[12],o[13]);}\n");
    let mut patches = BTreeMap::new();
    for (slot, (class, width, semantic, expected)) in [
        (0x101, 16, "g_vScreenSizeParam", &[0x90, 0x20][..]),
        (0x100, 12, "g_particleAmbient", &[0x300]),
        (0x100, 16, "g_fogRangeInfo", &[0x4a0, 0x420, 0x3d0]),
        (0x100, 12, "g_fogColorInfo", &[0x570, 0x450]),
        (0x100, 8, "g_fogDensityInfo", &[0x530]),
        (0x100, 16, "g_screenViewParameter", &[0x3f0, 0x250]),
        (0x102, 4, "g_fTransparencyRadial", &[0x4e0]),
        (0x102, 4, "g_fTransparencyPower", &[0x5b0]),
    ]
    .into_iter()
    .enumerate()
    {
        let row = pass + 0x40 + (14 + slot) * 16;
        ensure!(
            (
                p.u16(row)? as usize,
                p.u16(row + 2)?,
                p.u16(row + 4)?,
                p.u16(row + 6)?
            ) == (slot, 0, width, class)
                && text(p.ptr(row + 12)?)? == semantic,
            "UC1 mist FP binding {slot}"
        );
        let material = if class == 0x102 {
            Some(p.f32(p.ptr(row + 8)?)?)
        } else {
            None
        };
        let list = fp + p.u32(fp + 24 + slot * 4)? as usize;
        ensure!(
            p.u16(list)? as usize == expected.len(),
            "UC1 mist FP relocation count"
        );
        for (i, &at) in expected.iter().enumerate() {
            ensure!(
                16 * p.u16(list + 2 + 2 * i)? as usize == at
                    && patches.insert(at, (slot, width, material)).is_none(),
                "UC1 mist FP relocation address"
            );
        }
    }
    s.push_str(
        r#"
struct MistFragment { k:array<vec4f,6>, window_xy:vec4f };
@group(1) @binding(0) var<uniform> frag:MistFragment;
@group(1) @binding(1) var tex0:texture_2d<f32>;
@group(1) @binding(2) var smp0:sampler;
@group(1) @binding(3) var tex1:texture_2d<f32>;
@group(1) @binding(4) var smp1:sampler;
@group(1) @binding(23) var tex11:texture_2d<f32>;
@group(1) @binding(24) var smp11:sampler;
@fragment fn fs_main(i:V)->@location(0) vec4f{
 var r:array<vec4f,64>;var h:array<vec4f,64>;var cc=vec4f(0.);
 let xy=frag.window_xy;
 let window=vec4f(fma(i.pos.xy,xy.xy,xy.zw),i.pos.zw);
"#,
    );
    let mut pc = 0;
    let mut instructions = 0;
    let mut fetches = 0;
    let code = fp + p.u32(fp + 16)? as usize;
    loop {
        ensure!(pc + 16 <= 1488, "UC1 mist FP must terminate");
        let a = code + pc;
        let words =
            [p.u32(a)?, p.u32(a + 4)?, p.u32(a + 8)?, p.u32(a + 12)?].map(|v| v.rotate_left(16));
        let [dst, a, b, c] = words;
        let args = [a, b, c];
        let op = (dst >> 24) & 63;
        let mut next = pc + 16;
        let inline = if args.iter().any(|u| u & 3 == 2) {
            ensure!(next + 16 <= 1488, "UC1 mist FP inline bounds");
            let a = code + next;
            let mut vals = [p.u32(a)?, p.u32(a + 4)?, p.u32(a + 8)?, p.u32(a + 12)?]
                .map(|v| f32::from_bits(v.rotate_left(16)));
            let value = match patches.remove(&next) {
                Some((_, 4, Some(lit))) => {
                    vals[0] = lit;
                    literal(vals)?
                }
                Some((i, 16, None)) => format!("frag.k[{i}]"),
                Some((i, 12, None)) => format!("vec4f(frag.k[{i}].xyz,{:?})", vals[3]),
                Some((i, 8, None)) => format!("vec4f(frag.k[{i}].xy,{:?},{:?})", vals[2], vals[3]),
                Some(_) => anyhow::bail!("UC1 mist FP relocation type"),
                None => literal(vals)?,
            };
            next += 16;
            value
        } else {
            String::new()
        };
        if op == 0x12 {
            // The stock near-volume clip is KIL if cc.wwww is nonzero.
            ensure!(
                pc == 0x260 && words == [0x5200_187e, 0x1ff5_c800, 0x0001_c800, 0x0001_c800],
                "UC1 mist KIL flags"
            );
            s.push_str("if cc.w!=0. { discard; }\n");
        } else {
            let source = |i| {
                water_fp_source(args[i], dst, i, &inline, |attribute| match attribute {
                    0 => Ok("window".into()),
                    1 => Ok("i.col0".into()),
                    x @ 4..=10 => Ok(format!("i.t{}", x - 4)),
                    _ => anyhow::bail!("UC1 mist FP attribute {attribute}"),
                })
            };
            let x = source(0)?;
            let e = if op == 0xf {
                ensure!(
                    pc == 0x1a0 && words == [0x4f80_117e, 0x1c9c_000c, 0x0168_0002, 0x0001_c800],
                    "UC1 mist SEQ flags"
                );
                // RSX 0x0f is SEQ (SNE is 0x0e). The following
                // conditional KIL rejects only the zero reciprocal lane.
                format!("select(vec4f(0.),vec4f(1.),{x}=={})", source(1)?)
            } else {
                water_fp_expression(op, ((dst >> 17) & 15) as u8, &x, source, |unit, uv| {
                    ensure!(matches!(unit, 0 | 1 | 11), "UC1 mist sampler {unit}");
                    fetches += 1;
                    Ok(format!("textureSample(tex{unit},smp{unit},({uv}).xy)"))
                })?
            };
            store_water_fp(&mut s, e, pc, words)?;
        }
        instructions += 1;
        pc = next;
        if dst & 1 != 0 {
            ensure!(dst == 0x9c00_1081, "UC1 mist FRAG output");
            break;
        }
    }
    ensure!(
        pc == 1488 && instructions == 66 && fetches == 5 && patches.is_empty(),
        "UC1 mist FP coverage ({instructions}, {fetches})"
    );
    s.push_str("return h[0];}\n");
    let module = naga::front::wgsl::parse_str(&s)
        .map_err(|e| anyhow::anyhow!("{}", e.emit_to_string(&s)))?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::SHADER_FLOAT16_IN_FLOAT32,
    )
    .validate(&module)
    .map_err(|e| anyhow::anyhow!("{}", e.emit_to_string(&s)))?;
    Ok(s)
}

/// Raw birth packet for the scoped native persistent sphere. Produce no
/// draw until the separate PPU material/frame receivers are known.
#[derive(Clone, Debug)]
pub(crate) struct PreparedMist {
    pub(crate) position: [f32; 3],
    pub(crate) size: [f32; 3],
    pub(crate) rotation: [f32; 4],
    pub(crate) color: [f32; 4],
    pub(crate) lifetime: f32,
    pub(crate) pivot: [f32; 3],
    pub(crate) uv: [f32; 4],
    pub(crate) facing_full: f32,
    pub(crate) cull: super::ShaftDistance,
    pub(crate) birth_second: f64,
    pub(crate) phase: u16,
}

impl PreparedMist {
    pub(crate) fn from_spawner(
        group: &super::Group,
        s: &crate::scene::SpawnerRecord,
    ) -> Result<Option<Self>> {
        use super::{DispatchFrame, LOCATOR_SCALE, LegacyDispatch};
        if group.name != "group-jungle-falls-mist4" {
            return Ok(None);
        }
        let [e, splash] = group.emitters.as_slice() else {
            anyhow::bail!("UC1 mist native emitter count")
        };
        ensure!(
            e.name == "part-jungle-falls-mist4"
                && e.variant == 0x204
                && e.materials == [0x2d04_c58c]
                && splash.name == "part-jungle-falls-splash4"
                && splash.variant == 0x200,
            "UC1 stock mist/spray split"
        );
        let Some([sx, sy, sz, _]) = s.properties.iter().find_map(|(key, v)| match v {
            crate::ss::Property::Vec4(v) if *key == LOCATOR_SCALE => Some(*v),
            _ => None,
        }) else {
            return Ok(None);
        };
        let mut parent = [0; 32];
        parent[..4].copy_from_slice(&s.rotation.map(f32::to_bits));
        parent[4..7].copy_from_slice(&s.position.map(f32::to_bits));
        parent[8..11].copy_from_slice(&[sx, sy, sz].map(f32::to_bits));
        let mut p = [0; 32];
        p[..4].copy_from_slice(&parent[..4]);
        p[8..11].copy_from_slice(&parent[8..11]);
        let mut f = DispatchFrame {
            particle: &mut p,
            group: &parent,
            constants: &group.constants,
        };
        ensure!(
            e.dispatch[0].len() == 12
                && e.dispatch[1]
                    == [LegacyDispatch {
                        opcode: 0x19,
                        arguments: [0x10, 0x10, 0x40, 0x180, 0, 0, 0]
                    }]
                && group.constants.first() == Some(&0),
            "UC1 stock persistent mist dispatch"
        );
        f.execute(&e.dispatch[0])?;
        let lane4 = |off| -> Result<[f32; 4]> {
            Ok([
                f.read(off, 0)?,
                f.read(off, 1)?,
                f.read(off, 2)?,
                f.read(off, 3)?,
            ]
            .map(f32::from_bits))
        };
        let position = f.vec3(0x10)?;
        let size = f.vec3(0x20)?;
        let color = lane4(0x30)?;
        let rotation = lane4(0)?;
        let lifetime = f32::from_bits(f.read(0x64, 0)?);
        ensure!(
            lifetime.is_finite()
                && lifetime > 0.
                && position
                    .into_iter()
                    .chain(size)
                    .chain(color)
                    .chain(rotation)
                    .all(f32::is_finite),
            "UC1 native persistent mist birth packet"
        );
        let (uv, facing_full) = e.mist_uv.context("UC1 mist texture scroll declaration")?;
        Ok(Some(Self {
            position,
            size,
            color,
            rotation,
            lifetime,
            pivot: e.pivot_factors,
            uv,
            facing_full,
            cull: e.shaft_distance.context("UC1 mist distance declaration")?,
            birth_second: 0.,
            phase: 0,
        }))
    }

    pub(crate) fn draw_variables(&self, now: f64) -> Option<[f32; 4]> {
        let age = (now - self.birth_second) as f32;
        if !(0. ..self.lifetime).contains(&age) {
            return None;
        }
        // SPU 0x4450..0x44cc: scale the stored 16-bit birth phase by
        // 2^-16, take the low 8-bit index and convert elapsed ticks
        // by the installed 1/60 factor. No loop period on this owner.
        Some([f32::from(self.phase) * (1. / 65536.), 0., age, 0.])
    }

    /// Current retail perspective input. The AABB is not used: the
    /// type-2 packet tests the sphere at its shifted quad centre.
    #[allow(dead_code)]
    pub(crate) fn draw(
        &self,
        camera: &crysirror_scene::Camera,
        canvas: [u32; 2],
        origin: glam::Vec3,
    ) -> Option<(glam::Mat4, [f32; 4], [f32; 4], [f32; 4])> {
        use glam::{Mat4, Vec3};
        if canvas.contains(&0) || camera.orthographic.is_some() || self.pivot != [0.; 3] {
            return None;
        }
        let eye = Vec3::from_array(camera.eye);
        let target = Vec3::from_array(camera.target);
        let nominal_up = Vec3::from_array(camera.up);
        let forward = (target - eye).try_normalize()?;
        let right = forward.cross(nominal_up).try_normalize()?;
        let up = right.cross(forward);
        let center = Vec3::from_array(self.position) - origin;
        let size = Vec3::from_array(self.size);
        let (matrix, radial) = stock_sphere_quad(
            center,
            eye,
            forward,
            up,
            size,
            camera.near,
            self.facing_full,
        )?;
        let view = Mat4::look_at_rh(eye, target, up);
        let ratio = canvas[0] as f32 / canvas[1] as f32;
        let clip = (camera.projection(ratio) * view).transpose();
        let test = [
            clip.w_axis + clip.x_axis,
            clip.w_axis - clip.x_axis,
            clip.w_axis + clip.y_axis,
            clip.w_axis - clip.y_axis,
            clip.z_axis,
        ];
        let planes = test.map(|v| (v / v.truncate().length()).to_array());
        if !super::stock_sphere_in_planes(
            planes,
            matrix.w_axis.truncate().to_array(),
            size.z * 0.5,
        )? {
            return None;
        }
        let visibility = self.cull.from_points(camera.eye, center.to_array())?;
        let color = super::shaft::stock_constant_color(self.color, visibility)?;
        if color[3] == 0. {
            return None;
        }
        Some((
            matrix,
            matrix.w_axis.truncate().extend(size.z * 0.5).to_array(),
            radial,
            color,
        ))
    }
}

pub(crate) fn package(wgsl: &str) -> Result<Vec<u8>> {
    use crysirror_scene::program::*;
    let mut bindings = vec![
        BindingLayout::Uniform {
            group: 0,
            binding: 0,
            size: 22,
        },
        BindingLayout::Uniform {
            group: 1,
            binding: 0,
            size: 7,
        },
    ];
    for unit in [0, 1, 11] {
        bindings.push(BindingLayout::Texture {
            group: 1,
            binding: 1 + 2 * unit,
            dim: TextureKind::D2,
            sample: TextureSample::Float,
        });
        bindings.push(BindingLayout::Sampler {
            group: 1,
            binding: 2 + 2 * unit,
            comparison: false,
        });
    }
    // Material 162's input map selects positions 0, UV 48 and normals
    // 36 in the 56-byte immediate RSX quad at EBOOT 0x10059c50.
    let mut buf = Vec::from_iter(
        super::shaft::STOCK_QUAD
            .into_iter()
            .flat_map(|[x, y, z, u, v]| [x, y, z, u, v, 0., 0., 1.])
            .flat_map(f32::to_le_bytes),
    );
    let end = buf.len() as u32;
    buf.extend(
        super::shaft::STOCK_QUAD_INDICES
            .into_iter()
            .flat_map(u32::to_le_bytes),
    );
    encode_package(
        &ProgramPackage {
            vertex: wgsl.into(),
            fragment: wgsl.into(),
            bindings,
            skin: None,
            vertex_count: 4,
            indices: Some([end, buf.len() as u32]),
            streams: vec![VertexStream {
                stride: 32,
                bytes: [0, end],
                attributes: vec![
                    Attribute {
                        location: 0,
                        format: AttributeFormat::Float32x3,
                        offset: 0,
                    },
                    Attribute {
                        location: 1,
                        format: AttributeFormat::Float32x2,
                        offset: 12,
                    },
                    Attribute {
                        location: 2,
                        format: AttributeFormat::Float32x3,
                        offset: 20,
                    },
                ],
            }],
        },
        &buf,
    )
}

/// The original material-state encoder (PPU 0x4ccc20..0x4ccca4)
/// reads both alpha and RGB factors. RGB is in the low half of RSX
/// SFACTOR / DFACTOR (0x314 / 0x318), alpha in the high half.
/// The PPU interleaves source offsets 0x30/0x34 and destination
/// 0x32/0x36; the two disc words are not the two RSX arguments.
pub(super) fn fixed_state(words: [u32; 6]) -> Result<crysirror_scene::program::ProgramState> {
    use crysirror_scene::program::*;
    ensure!(
        words
            == [
                0x7a80_0000,
                0x0207_0203,
                0,
                0x8006_8006,
                0x0302_0303,
                0x0001_0303
            ],
        "UC1 mist material 162 fixed depth/blend state"
    );
    Ok(ProgramState {
        blend: Some([
            BlendComponent {
                src: Factor::SrcAlpha,
                dst: Factor::OneMinusSrcAlpha,
                op: BlendOp::Add,
            },
            BlendComponent {
                src: Factor::One,
                dst: Factor::OneMinusSrcAlpha,
                op: BlendOp::Add,
            },
        ]),
        write_mask: 7,
        depth_compare: Compare::LessEqual,
        depth_write: false,
        cull: Cull::None,
        depth_bias: 0,
        depth_bias_slope: 0.,
    })
}

#[test]
#[ignore = "reads mounted UC1 EBOOT and emitted package"]
fn uc1_particle_mist_quad_preserves_retail_position_uv_and_normal() -> Result<()> {
    let root =
        std::path::PathBuf::from(std::env::var_os("ND_UC1_MAIN").context("set ND_UC1_MAIN")?);
    let eboot = std::fs::read(root.join("../../EBOOT.elf"))?;
    let bytes = package("@vertex fn vs_main()->@builtin(position) vec4f {return vec4f(0.);}")?;
    let (program, stream) = crysirror_scene::program::decode_package(&bytes)?;
    assert_eq!(program.streams[0].stride, 32);
    assert_eq!(program.bindings.len(), 8);
    for i in 0..4 {
        for (h, rsx) in [0, 4, 8, 48, 52, 36, 40, 44].into_iter().enumerate() {
            let at = 0x7c0000 + 0x59c50 + i * 56 + rsx;
            let end = i * 32 + h * 4;
            assert_eq!(
                u32::from_le_bytes(stream[end..end + 4].try_into()?),
                u32::from_be_bytes(eboot[at..at + 4].try_into()?)
            );
        }
    }
    Ok(())
}

/// Resolved registers staged separately from birth/culling. All dynamic
/// packet rows must come from the current frame; the native depth input
/// is not populated by uploaded image files or a zero fallback.
#[allow(dead_code)]
pub(crate) struct RegisterFrame {
    pub(crate) canvas: [u32; 2],
    pub(crate) camera: crysirror_scene::Camera,
    pub(crate) world: glam::Mat4,
    pub(crate) world_it: glam::Mat4,
    pub(crate) sun: [f32; 4],
    pub(crate) direction: [f32; 4],
    pub(crate) light_scale: [f32; 4],
    pub(crate) tint: [f32; 4],
    pub(crate) ambient: [f32; 4],
    pub(crate) fog_range: [f32; 4],
    pub(crate) fog_color: [f32; 4],
    pub(crate) fog_density: [f32; 4],
    pub(crate) center: [f32; 4],
    pub(crate) radial: [f32; 4],
    pub(crate) particle: [f32; 4],
    pub(crate) uv: [f32; 4],
    pub(crate) color: [f32; 4],
}

#[allow(dead_code)]
impl RegisterFrame {
    pub(crate) fn spec(
        self,
        package: String,
        files: [String; 2],
    ) -> Result<crysirror_scene::program::ProgramSpec> {
        use crysirror_scene::program::*;
        use glam::{Mat4, Vec3};
        let [w, h] = self.canvas.map(|v| v as f32);
        let camera = self.camera;
        ensure!(
            w > 0. && h > 0. && camera.orthographic.is_none(),
            "UC1 mist must have current perspective lens"
        );
        let [ex, ey, ez] = camera.eye;
        let lens = Mat4::look_at_rh(
            Vec3::from_array(camera.eye),
            Vec3::from_array(camera.target),
            Vec3::from_array(camera.up),
        );
        let projection = camera.projection(w / h);
        ensure!(
            camera.near > 0. && camera.far > camera.near,
            "UC1 mist depth projection extent"
        );
        // 0x48b410..0x48b45c in the original multiplies the signed
        // clip-Z coefficients by 1/2 and adds 1/2 to the constant.
        // The client perspective already represents 0..1 depth.
        let depth_reconstruction = [
            -projection.z_axis.z,
            projection.w_axis.z,
            projection.x_axis.x.recip(),
            projection.y_axis.y.recip(),
        ];
        let vertex = self
            .world
            .to_cols_array()
            .into_iter()
            .chain(self.world_it.to_cols_array())
            .chain((projection * lens).to_cols_array())
            .chain([ex, ey, ez, 1.])
            .chain(self.sun)
            .chain(self.direction)
            .chain(self.light_scale)
            .chain(self.tint)
            .chain(self.center)
            .chain(self.radial)
            .chain(self.particle)
            .chain(self.uv)
            .chain(self.color)
            .collect::<Vec<_>>();
        let fragment = [
            [1. / w, 1. / h, -1. / w, -1. / h],
            self.ambient,
            self.fog_range,
            self.fog_color,
            self.fog_density,
            depth_reconstruction,
            [1., -1., 0., h],
        ];
        ensure!(
            vertex.len() == 88
                && vertex
                    .iter()
                    .chain(fragment.iter().flatten())
                    .all(|v| v.is_finite()),
            "UC1 mist renderer register rows"
        );
        let uniforms = vec![
            UniformData {
                group: 0,
                binding: 0,
                words: vertex.into_iter().map(f32::to_bits).collect(),
            },
            UniformData {
                group: 1,
                binding: 0,
                words: fragment.into_iter().flatten().map(f32::to_bits).collect(),
            },
        ];
        let [height, color] = files;
        let mut textures = Vec::new();
        let mut samplers = Vec::new();
        for (unit, image, scene) in [
            (0, Some(height), None),
            (1, Some(color), None),
            (11, None, Some(SceneTexture::NativePackedDepth)),
        ] {
            textures.push(TextureData {
                group: 1,
                binding: 1 + 2 * unit,
                image,
                srgb: unit == 1,
                fallback: [0.; 4],
                scene,
                bottom_up: unit < 2,
            });
            let edge = if unit == 11 {
                Address::Clamp
            } else {
                Address::Repeat
            };
            let filter = if unit == 11 {
                Filter::Nearest
            } else {
                Filter::Linear
            };
            samplers.push(SamplerSpec {
                group: 1,
                binding: 2 + 2 * unit,
                mag: filter,
                min: filter,
                mip: filter,
                address: [edge; 3],
                compare: None,
                anisotropy: 1,
            });
        }
        let spec = ProgramSpec {
            package,
            uniforms,
            textures,
            samplers,
            state: fixed_state([
                0x7a80_0000,
                0x0207_0203,
                0,
                0x8006_8006,
                0x0302_0303,
                0x0001_0303,
            ])?,
            queue: 3000,
            shared: Vec::new(), skin: None,
        };
        spec.validate()?;
        Ok(spec)
    }
}

#[test]
fn mist_register_layout_requires_packed_depth_and_original_blend() -> Result<()> {
    use crysirror_scene::program::*;
    let f = RegisterFrame {
        canvas: [1280, 720],
        camera: crysirror_scene::Camera {
            eye: [0., 0., 3.],
            target: [0.; 3],
            up: [0., 1., 0.],
            fov_y_degrees: 45.,
            near: 0.1,
            far: 150.,
            orthographic: None,
        },
        world: glam::Mat4::IDENTITY,
        world_it: glam::Mat4::IDENTITY,
        sun: [0.; 4],
        direction: [0.; 4],
        light_scale: [0.; 4],
        tint: [0.; 4],
        ambient: [0.; 4],
        fog_range: [0.; 4],
        fog_color: [0.; 4],
        fog_density: [0.; 4],
        center: [0.; 4],
        radial: [0.; 4],
        particle: [0.; 4],
        uv: [0.; 4],
        color: [0.; 4],
    };
    let s = f.spec("native-mist".into(), ["height".into(), "color".into()])?;
    assert_eq!(
        (s.uniforms[0].words.len(), s.uniforms[1].words.len()),
        (88, 28)
    );
    assert_eq!(s.textures[2].scene, Some(SceneTexture::NativePackedDepth));
    assert_eq!(s.samplers[2].min, Filter::Nearest);
    assert_eq!(s.state.blend.unwrap()[0].src, Factor::SrcAlpha);
    assert_eq!(s.state.blend.unwrap()[1].src, Factor::One);
    assert!(s.textures[1].srgb && !s.textures[0].srgb && !s.state.depth_write);
    Ok(())
}

/// Particle cull 0x3aa8..0x3dbc after the ordinary unparented birth
/// path: keeps a view-facing frame close to the eye and gradually
/// pivots toward the particle-centred ray from cap/2 to cap. Translation
/// meets the near clip along the same mixed ray. Independent replay of
/// the original instruction words covered 192 tilted/rolled samples.
#[allow(dead_code)]
pub(crate) fn stock_sphere_quad(
    center: glam::Vec3,
    eye: glam::Vec3,
    forward: glam::Vec3,
    up: glam::Vec3,
    size: glam::Vec3,
    near: f32,
    facing_full: f32,
) -> Option<(glam::Mat4, [f32; 4])> {
    use glam::Mat4;
    let from_eye = center - eye;
    let distance = from_eye.dot(forward);
    if !distance.is_finite()
        || distance <= 0.
        || near <= 0.
        || facing_full <= 0.
        || size.min_element() <= 0.
        || ![near, facing_full].into_iter().all(f32::is_finite)
        || !size.is_finite()
    {
        return None;
    }
    let radius = size.z * 0.5;
    let toward_eye = (-from_eye).try_normalize()?;
    let t = (2. * distance.abs() / facing_full - 1.).clamp(0., 1.);
    let z = (-forward).lerp(toward_eye, t);
    let x = up.cross(z).try_normalize()?;
    let y = z.cross(x).try_normalize()?;
    let offset = (distance - radius).max(near) - distance;
    let translation =
        center + offset * forward + (t * offset / distance) * (from_eye - distance * forward);
    let quad = Mat4::from_cols(
        (size.x * x).extend(0.),
        (size.y * y).extend(0.),
        (size.z * z).extend(0.),
        translation.extend(1.),
    );
    let radial = [
        0.5 * size.x,
        0.5 * size.y,
        radius,
        ((radius + near - distance) / size.z).max(0.),
    ];
    (quad.is_finite() && radial.iter().all(|v| v.is_finite())).then_some((quad, radial))
}

#[test]
fn sphere_quad_matches_independent_mist_spu_packet_replay() {
    use glam::Vec3;
    // Expected rows were captured from particle_cull before the PPU
    // transpose, not obtained by fitting image pixels.
    for (p, forward, up, want, radial_w) in [
        (
            [3., 0., -2.],
            [0., 0., -1.],
            [0., 1., 0.],
            [
                [9., 0., 0., 0.],
                [0., 7., 0., 0.],
                [0., 0., 9., 0.],
                [3., 0., -0.100000024, 1.],
            ],
            0.2888889,
        ),
        (
            [8., 0., -12.],
            [0., 0., -1.],
            [0., 1., 0.],
            [
                [8.832179, 0., 1.7299172, 0.],
                [0., 7., 0., 0.],
                [-1.6641008, 0., 8.496151, 0.],
                [7., 0., -7.5, 1.],
            ],
            0.,
        ),
    ] {
        let (m, r) = stock_sphere_quad(
            p.into(),
            Vec3::ZERO,
            forward.into(),
            up.into(),
            Vec3::new(9., 7., 9.),
            0.1,
            18.,
        )
        .unwrap();
        assert!((r[3] - radial_w).abs() < 0.0001);
        for (a, b) in m
            .to_cols_array()
            .into_iter()
            .zip(want.into_iter().flatten())
        {
            assert!((a - b).abs() < 0.0001, "{a} != {b}");
        }
    }
}
