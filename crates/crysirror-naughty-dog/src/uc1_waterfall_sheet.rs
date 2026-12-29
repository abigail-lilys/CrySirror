// SPDX-License-Identifier: MPL-2.0
//! BCUS98103 waterfall PM mesh, normal forward pass. Translate the authored
//! RSX pair and material bindings; no program bytes are stored in the engine.
use super::*;
use std::fmt::Write as _;

pub(crate) const MATERIAL: &str = "Levels/water/!Templates/Waterfall-U0-U1/Default";
const VP_KEY: u64 = 0xb39120941714a794;
const FP_KEY: u64 = 0x9d65f9ea36078e63;
const FILES: [u32; 3] = [0xe2702344, 0xfae2f859, 0x29c0175f];
const UNITS: [u32; 6] = [0, 1, 2, 12, 14, 15];

pub(crate) fn mounted_pass(p: &Loaded) -> Result<Option<(usize, usize, usize, usize)>> {
    let Some(t) = p
        .directory
        .items
        .iter()
        .find(|x| x.kind == "MATERIAL_TABLE_1")
        .map(|x| x.payload_offset as usize)
    else {
        return Ok(None);
    };
    let count = p.u32(t + 12)? as usize;
    ensure!(count < 65536, "UC1 waterfall material count");
    let table = p.ptr(t + 32)?;
    let mut material = None;
    for i in 0..count {
        let m = p.ptr(table + 4 * i)?;
        if name(p, p.ptr(m)?)? == MATERIAL {
            ensure!(
                material.replace(m).is_none(),
                "duplicate UC1 waterfall material"
            );
        }
    }
    let Some(m) = material else {
        return Ok(None);
    };
    let root = p.ptr(m + 16)?;
    let shaders = p.ptr(t + 28)?;
    let mut hit = None;
    for i in [0, 2] {
        let conversion = p.ptr(root + 4 * i)?;
        let pass = p.ptr(p.ptr(conversion + 16)?)?;
        let selector = p.u32(pass)? as usize;
        ensure!(
            p.u32(conversion + 4)? == 15 + i as u32 / 2 && selector < p.u32(t + 8)? as usize,
            "UC1 waterfall draw selector"
        );
        let v = p.ptr(shaders + 24 * selector + 16)?;
        let f = p.ptr(shaders + 24 * selector + 20)?;
        let vb = v + p.u32(v + 16)? as usize;
        let fb = f + p.u32(f + 16)? as usize;
        ensure!(
            (
                p.u16(v)?,
                p.u32(f)?,
                p.u32(v + 20)?,
                p.u32(f + 20)?,
                p.u32(pass + 16)?
            ) == (61, 5808, 1, 21, 40),
            "UC1 waterfall program layout"
        );
        ensure!(
            hash(
                p.data
                    .get(vb..vb + 61 * 16)
                    .context("waterfall vertex program bounds")?
            ) == VP_KEY
                && hash(
                    p.data
                        .get(fb..fb + 5808)
                        .context("waterfall fragment program bounds")?
                ) == FP_KEY,
            "UC1 waterfall original pair"
        );
        for (j, word) in [
            0x7b800000, 0x02070203, 0, 0x80068006, 0x03020303, 0x00010303, 0, 0,
        ]
        .into_iter()
        .enumerate()
        {
            ensure!(
                p.u32(pass + 32 + 4 * j)? == word,
                "UC1 waterfall blend/depth word {j}"
            );
        }
        if i == 0 {
            hit = Some((m, pass, v, f));
        }
    }
    Ok(hit)
}

fn name(p: &Loaded, at: usize) -> Result<&str> {
    let s = p.data.get(at..).context("waterfall string pointer")?;
    let count = s
        .iter()
        .take(1024)
        .position(|b| *b == 0)
        .context("waterfall string terminator")?;
    Ok(std::str::from_utf8(&s[..count])?)
}

fn partial(p: &Loaded, at: usize, width: u16) -> Result<[f32; 4]> {
    let mut lanes = [0.; 4];
    for (j, slot) in lanes[..usize::from(width / 4)].iter_mut().enumerate() {
        *slot = p.f32(at + 4 * j)?;
    }
    Ok(lanes)
}

pub(crate) fn wgsl(p: &Loaded, pass: usize, vp: usize, fp: usize) -> Result<String> {
    let mut s = String::from(
        r#"
struct VertexRegisters {
    world: mat4x4<f32>, world_it:mat4x4<f32>, vp: mat4x4<f32>,
    eye: vec4<f32>, clock:vec4<f32>, direction:vec4<f32>, tint:vec4<f32>,
};
struct FragmentRegisters { k:array<vec4<f32>,16>, fragment_xy_rsx:vec4<f32> };
struct SheetVaryings {
    @builtin(position) pos:vec4<f32>, @location(0) col0:vec4<f32>,
    @location(1) t0:vec4<f32>, @location(2) t1:vec4<f32>,
    @location(3) t2:vec4<f32>, @location(4) t3:vec4<f32>,
    @location(5) t4:vec4<f32>, @location(6) t5:vec4<f32>,
    @location(7) t6:vec4<f32>, @location(8) t7:vec4<f32>,
};
@group(0) @binding(0) var<uniform> g:VertexRegisters;
@group(1) @binding(0) var<uniform> frag:FragmentRegisters;
@vertex fn vs_main(@location(0) pos:vec3<f32>, @location(1) uv:vec2<f32>,
    @location(2) normal:vec3<f32>, @location(3) tangent:vec4<f32>,
    @location(4) color:vec3<f32>) -> SheetVaryings {
    let attr0=vec4<f32>(pos,1.); let attr1=vec4<f32>(uv,0.,1.);
    let attr2=vec4<f32>(normal,1.); let attr3=tangent; let attr4=vec4<f32>(color,1.);
    var r:array<vec4<f32>,64>; var o:array<vec4<f32>,16>;
    let world=transpose(g.world); let nit=transpose(g.world_it); let vp=transpose(g.vp);
    let c4=world[0]; let c5=world[1]; let c6=world[2]; let c7=world[3];
    let c8=nit[0]; let c9=nit[1]; let c10=nit[2]; let c11=nit[3];
    let c16=vp[0]; let c17=vp[1]; let c18=vp[2]; let c19=vp[3];
    let c20=g.eye; let c22=g.clock; let c467=g.direction; let c466=g.tint;
"#,
    );
    for (i, (slot, width, kind, key)) in [
        (4, 64, 0, "g_mWorld"),
        (8, 64, 0, "g_mWorldIT"),
        (16, 64, 0, "g_mVP"),
        (20, 16, 0, "g_vCameraPosition"),
        (22, 4, 0, "g_time"),
        (
            467,
            16,
            0,
            "g_leGameLightDatabase.dirLightArray[0].directionVector",
        ),
        (466, 12, 0, "g_particleTint"),
        (465, 4, 2, "g_fPhaseOffset"),
        (464, 4, 2, "g_fScrollU"),
        (463, 4, 2, "g_fScrollV"),
        (462, 4, 2, "g_fDepthBlend"),
        (461, 4, 2, "g_fDepthRange"),
        (460, 4, 2, "g_fNearFadeDistance"),
    ]
    .into_iter()
    .enumerate()
    {
        let row = pass + 64 + 16 * i;
        ensure!(
            (p.u16(row)?, p.u16(row + 4)?, p.u16(row + 6)?) == (slot, width, kind)
                && name(p, p.ptr(row + 12)?)? == key,
            "UC1 waterfall vertex binding {i}"
        );
        if kind == 2 {
            writeln!(
                s,
                "let c{slot}={};",
                constant(partial(p, p.ptr(row + 8)?, width)?)?
            )?;
        }
    }
    ensure!(p.u32(vp + 24)? == 459, "UC1 waterfall stock inline slot");
    writeln!(
        s,
        "let c459={};",
        constant(floats(p, (vp + 28 + 15) & !15)?)?
    )?;
    emit_rsx_vertex_ops(p, vp + p.u32(vp + 16)? as usize, 61, &mut s, |i| {
        ensure!(i < 5, "UC1 waterfall vertex attribute {i}");
        Ok(format!("attr{i}"))
    })?;
    s.push_str("return SheetVaryings(o[0],o[1],o[7],o[8],o[9],o[10],o[11],o[12],o[13],o[14]);}\n");

    let mut patches = BTreeMap::new();
    for (slot, (key, width, selector, offsets)) in [
        ("g_vCameraPosition", 16, 0, &[0x60][..]),
        ("g_vLodLerp", 8, 0, &[0x10a0]),
        ("g_vScreenSizeParam", 16, 0, &[0x14c0]),
        (
            "g_leGameLightDatabase.dirLightArray[0].color",
            16,
            0,
            &[0x1070],
        ),
        (
            "g_leGameLightDatabase.dirLightArray[0].directionVector",
            16,
            16,
            &[0xd70, 0xd50, 0x1b0, 0x100],
        ),
        ("g_shadowParameters[0]", 16, 0, &[0xec0]),
        ("g_shadowParameters[1]", 16, 16, &[0xe30]),
        ("g_shadowParameters[3]", 16, 48, &[0xdf0]),
        ("g_shadowParameters[4]", 16, 64, &[0xdb0]),
        ("g_shadowParameters[5]", 16, 80, &[0xd90]),
        ("g_worldToViewMatrixZ", 16, 0, &[0xe10]),
        ("g_particleLightScale", 12, 0, &[0x12c0]),
        ("g_particleAmbient", 12, 0, &[0x12a0]),
        ("g_fogRangeInfo", 16, 0, &[0x1560, 0x1540, 0x1520]),
        ("g_fogColorInfo", 12, 0, &[0x1690, 0x15f0]),
        ("g_fogDensityInfo", 8, 0, &[0x1650]),
        ("g_fRelativeScrollU", 16, 0, &[0x3b0, 0x200, 0x1e0, 0x40]),
        ("g_fRelativeScrollV", 16, 0, &[0x3d0, 0x350, 0x90, 0x20]),
        ("g_fParallaxDepth", 16, 0, &[0x250]),
        ("g_fTransparencyFresnel", 4, 0, &[0x1280, 0x570]),
        ("g_cDiffuseColor", 12, 0, &[0x1630]),
    ]
    .into_iter()
    .enumerate()
    {
        let row = pass + 64 + (13 + slot) * 16;
        let kind = if slot >= 16 {
            0x102
        } else if matches!(slot, 2 | 10) {
            0x101
        } else {
            0x100
        };
        ensure!(
            (
                p.u16(row)? as usize,
                p.u16(row + 2)?,
                p.u16(row + 4)?,
                p.u16(row + 6)?
            ) == (slot, selector, width, kind)
                && name(p, p.ptr(row + 12)?)? == key,
            "UC1 waterfall fragment binding {slot}"
        );
        if kind == 0x100 {
            let banks = [
                0xe, 0x69, 0, 0xc, 0xc, 0x55, 0x55, 0x55, 0x55, 0x55, 0, 0x4f, 0x50, 0x56, 0x57,
                0x58,
            ];
            ensure!(
                p.u32(row + 8)? == banks[slot],
                "UC1 waterfall renderer block {slot}"
            );
        }
        let data = (kind == 0x102)
            .then(|| partial(p, p.ptr(row + 8)?, width))
            .transpose()?;
        let reloc = fp + p.u32(fp + 24 + slot * 4)? as usize;
        ensure!(
            usize::from(p.u16(reloc)?) == offsets.len(),
            "UC1 waterfall immediate count"
        );
        for (j, &offset) in offsets.iter().enumerate() {
            ensure!(
                usize::from(p.u16(reloc + 2 + 2 * j)?) * 16 == offset
                    && patches.insert(offset, (slot, width, data)).is_none(),
                "UC1 waterfall relocation"
            );
        }
    }
    for unit in UNITS {
        let (t, smp) = if unit == 12 {
            ("texture_depth_2d", "sampler_comparison")
        } else {
            ("texture_2d<f32>", "sampler")
        };
        writeln!(s, "@group(1) @binding({}) var tex{unit}:{t};", 1 + unit * 2)?;
        writeln!(
            s,
            "@group(1) @binding({}) var smp{unit}:{smp};",
            2 + unit * 2
        )?;
    }
    s.push_str(
        r#"
@fragment fn fs_main(i:SheetVaryings)->@location(0) vec4<f32> {
    var r:array<vec4<f32>,64>; var h:array<vec4<f32>,64>; var cc=vec4<f32>(0.);
    let xy=frag.fragment_xy_rsx;
    let window=vec4<f32>(fma(i.pos.xy,xy.xy,xy.zw),i.pos.zw);
"#,
    );
    let (mut pc, mut count, mut fetches, mut fences) = (0, 0, 0, 0);
    let fbase = fp + p.u32(fp + 16)? as usize;
    loop {
        ensure!(pc + 16 <= 5808, "UC1 waterfall missing FP end");
        count += 1;
        let at = fbase + pc;
        let w = [p.u32(at)?, p.u32(at + 4)?, p.u32(at + 8)?, p.u32(at + 12)?]
            .map(|x| x.rotate_left(16));
        let [dst, a, b, c] = w;
        let reg = [a, b, c];
        let mut next = pc + 16;
        let mut inline = String::new();
        if reg.iter().any(|x| x & 3 == 2) {
            ensure!(next + 16 <= 5808, "UC1 waterfall constant bounds");
            let at = fbase + next;
            let mut lanes = [p.u32(at)?, p.u32(at + 4)?, p.u32(at + 8)?, p.u32(at + 12)?]
                .map(|x| f32::from_bits(x.rotate_left(16)));
            inline = match patches.remove(&next) {
                Some((_, width, Some(data))) => {
                    let n = usize::from(width / 4);
                    lanes[..n].copy_from_slice(&data[..n]);
                    constant(lanes)?
                }
                Some((slot, 16, None)) => format!("frag.k[{slot}]"),
                Some((slot, 12, None)) => format!("vec4<f32>(frag.k[{slot}].xyz,{:?})", lanes[3]),
                Some((slot, 8, None)) => {
                    format!("vec4<f32>(frag.k[{slot}].xy,{:?},{:?})", lanes[2], lanes[3])
                }
                Some(_) => bail!("UC1 waterfall patch width"),
                None => constant(lanes)?,
            };
            next += 16;
        }
        let opcode = (dst >> 24) & 63;
        if matches!(opcode, 0x3d | 0x3e) {
            // Original RSX fetch dependency fences; WGSL's ordered SSA data
            // dependencies already carry these, so no arithmetic is emitted.
            let expected = [
                0x4d0, 0x530, 0x580, 0x870, 0x8b0, 0x970, 0xbf0, 0xc90, 0x1080, 0x1230, 0x1300,
            ];
            ensure!(
                expected.get(fences) == Some(&pc)
                    && next == pc + 16
                    && w == [
                        if pc == 0x970 { 0x7e001e7e } else { 0x7d001e7e },
                        0x1c9dc800,
                        0x1c800,
                        0x1c800
                    ],
                "UC1 waterfall native fence"
            );
            fences += 1;
            pc = next;
            continue;
        }
        let operand = |slot| {
            water_fp_source(reg[slot], dst, slot, &inline, |attr| {
                Ok(match attr {
                    0 => "window".into(),
                    1 => "i.col0".into(),
                    x @ 4..=11 => format!("i.t{}", x - 4),
                    _ => bail!("UC1 waterfall fragment attribute {attr}"),
                })
            })
        };
        let x = operand(0)?;
        let e = water_fp_expression(
            opcode,
            ((dst >> 17) & 15) as u8,
            &x,
            operand,
            |unit, coord| {
                ensure!(
                    UNITS.contains(&u32::from(unit)),
                    "UC1 waterfall texture unit {unit}"
                );
                fetches += 1;
                Ok(if unit == 12 {
                    ensure!(
                        pc == 0x1050 && (dst >> 9) & 15 == 1,
                        "UC1 waterfall shadow comparison lane"
                    );
                    format!("vec4<f32>(textureSampleCompare(tex12,smp12,({coord}).xy,({coord}).z))")
                } else {
                    format!("textureSample(tex{unit},smp{unit},({coord}).xy)")
                })
            },
        )?;
        store_water_fp(&mut s, e, pc, w)?;
        pc = next;
        if dst & 1 != 0 {
            ensure!(dst == 0x82401081, "UC1 waterfall final H0 alpha");
            break;
        }
    }
    ensure!(
        pc == 5808 && count == 274 && fetches == 15 && fences == 11 && patches.is_empty(),
        "UC1 waterfall fragment translation coverage"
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

pub(crate) struct Mounted {
    pub(crate) package: String,
    files: [String; 3],
    local: glam::Mat4,
    origin: glam::Vec3,
    lod_lerp: [f32; 2],
    pub(crate) entity: Option<u32>,
    pub(crate) vertices: u32,
    pub(crate) triangles: usize,
    pub(crate) mips: [u32; 3],
}

fn file_images(p: &Loaded, reader: &dyn AssetReader, pass: usize) -> Result<[(Vec<u8>, u32); 3]> {
    let mut files: [Option<_>; 3] = Default::default();
    for (i, (want_slot, semantic)) in [
        (12, "SunlightShadowMapSampler"),
        (15, "SunlightShadowMatrixSampler"),
        (14, "PrimaryDepthBufferSampler"),
        (1, ""),
        (2, ""),
        (0, ""),
    ]
    .into_iter()
    .enumerate()
    {
        let row = pass + 64 + (34 + i) * 16;
        ensure!(
            p.u16(row)? == want_slot && p.u16(row + 6)? == if i < 3 { 0x201 } else { 0x202 },
            "UC1 waterfall sampler binding {i}"
        );
        let sampler = p.ptr(row + 12)?;
        if i < 3 {
            ensure!(
                name(p, p.ptr(row + 8)?)? == semantic,
                "UC1 waterfall scene input {i}"
            );
            continue;
        }
        let slot = usize::from(want_slot);
        let id = p.u32(p.ptr(sampler)?)?;
        ensure!(
            id == FILES[slot]
                && p.u32(sampler + 4)? == 0x2703
                && p.u32(sampler + 8)? == 0x2601
                && p.u32(sampler + 12)? == u32::from(slot != 0),
            "UC1 waterfall file sampler {slot}"
        );
        let item = p
            .directory
            .items
            .iter()
            .find(|x| {
                x.kind == "VRAM_DESC" && p.u32(x.payload_offset as usize + 12).ok() == Some(id)
            })
            .context("UC1 waterfall VRAM descriptor")?;
        let desc = crate::texture::VramDesc::read(reader, item.payload_offset)?;
        let packed = if slot == 2 {
            desc.encode_uc1_bc2(reader, p.directory.texture_base)?
        } else {
            desc.encode_native_2d_bc(reader, p.directory.texture_base)?
        };
        files[slot] = Some((packed, desc.levels));
    }
    let [Some(a), Some(b), Some(c)] = files else {
        bail!("UC1 waterfall all original textures are required");
    };
    Ok([a, b, c])
}

pub(crate) fn install(
    p: &Loaded,
    reader: &dyn AssetReader,
    meshes: &mut [crate::mesh::Mesh],
    origin: glam::Vec3,
    mut upload: impl FnMut(&[u8]) -> Result<String>,
) -> Result<Option<Mounted>> {
    let Some((material, pass, vp, fp)) = mounted_pass(p)? else {
        return Ok(None);
    };
    let mut headers = Vec::new();
    for item in p
        .directory
        .items
        .iter()
        .filter(|x| x.kind == "PM_COLLECTION_2")
    {
        let base = item.payload_offset as usize;
        let count = p.u32(base)? as usize;
        if count == crate::mesh::COLLISION_COLLECTION {
            continue;
        }
        ensure!(count <= 4096, "UC1 waterfall collection size");
        for i in 0..count {
            let owner = p.ptr(base + 4 + 4 * i)?;
            headers.push((p.ptr(owner)?, owner));
        }
    }
    ensure!(
        headers.len() == meshes.len(),
        "UC1 waterfall owners do not match collection"
    );
    let mut target = None;
    for (mi, (mesh, (header, owner))) in meshes.iter().zip(headers).enumerate() {
        for (gi, group) in mesh.groups.iter().enumerate() {
            if group.material.name != MATERIAL {
                continue;
            }
            let surface = p.ptr(p.ptr(header + 16)? + 16 * gi)?;
            let native = p.ptr(surface)?;
            ensure!(
                native == material
                    && mesh.instances.len() == 1
                    && group.fragments.len() == 4
                    && target.replace((mi, gi, header, owner)).is_none(),
                "UC1 waterfall original placed waterfall group: header {header:#x}, material {native:#x} expected {material:#x}, {} placements, skinned {}, fragments {:?}",
                mesh.instances.len(),
                mesh.skinned,
                group.fragments
            );
        }
    }
    let (mi, gi, header, owner) = target.context("UC1 waterfall original owner not found")?;
    let mesh = &meshes[mi];
    let local = glam::Mat4::from_cols_array(&mesh.instances[0]);
    ensure!(
        local == glam::Mat4::IDENTITY,
        "UC1 waterfall stock placement"
    );
    let range = mesh.groups[gi].fragments.clone();
    // UC1's 0x010a header encodes ten placed joints in byte 1;
    // halfword +2 is zero, so the later-title generic pose path
    // treats this older yet genuinely skinned stream as unposed.
    ensure!(
        p.u16(header)? == 0x010a && p.u16(header + 2)? == 0 && p.u32(owner + 8)? == 1,
        "UC1 waterfall original placed palette layout"
    );
    let instance = p.ptr(p.ptr(owner + 4)?)?;
    let base = p.ptr(instance + 0x10)?;
    let mut rows = Vec::new();
    for j in 0..10 {
        let at = base + 48 * j;
        let m = [floats(p, at)?, floats(p, at + 16)?, floats(p, at + 32)?];
        ensure!(
            m.into_iter().flatten().all(f32::is_finite),
            "UC1 waterfall placed joint values"
        );
        rows.push(m);
    }
    let pose = crate::mesh::PlacedPoses {
        ids: vec![1],
        palettes: vec![rows],
    };
    let surface = p.ptr(p.ptr(header + 16)? + 16 * gi)?;
    let format = p.ptr(p.ptr(surface + 4)? + 8)?;
    ensure!(
        p.u16(format + 4)? == 5
            && p.u16(format + 6)? == 31
            && p.u32(format + 16)? == 0x15530010
            && p.u32(p.ptr(surface + 16)? + 8)? & 255 == 0x34,
        "UC1 waterfall stock UB3 vertex fetch"
    );
    let list = p.ptr(header + 20)?;
    let (mut bytes, mut indices) = (Vec::new(), Vec::new());
    let mut has_color = [false; 3];
    for ix in range.clone() {
        let source = p.ptr(list + 4 * ix)?;
        let f = &mesh.fragments[ix];
        let n = f.positions.len();
        let authored = crate::mesh::uc1_waterfall_source_bytes(
            p,
            source,
            p.u32(p.ptr(source + 36)?)? as usize,
        )?;
        ensure!(
            n == f.skin.len()
                && n == f.uvs.len()
                && n == f.normals.len()
                && n == f.tangents.len()
                && n == authored.len(),
            "UC1 waterfall authored vertex stream length at {source:#x}: positions {n}, skin {}, UV {}, normal {}, tangent {}, color {}",
            f.skin.len(),
            f.uvs.len(),
            f.normals.len(),
            f.tangents.len(),
            authored.len()
        );
        ensure!(
            f.skin
                .iter()
                .flatten()
                .all(|(joint, w)| *joint < 10 && w.is_finite()),
            "UC1 waterfall placed joint influence"
        );
        let base = (bytes.len() / 60) as u32;
        for (i, v) in authored.into_iter().enumerate() {
            for j in 0..3 {
                has_color[j] |= v[j] > 0.;
            }
            let pos = pose.vector(1, f, i, f.positions[i], false);
            let normal = pose.vector(1, f, i, f.normals[i], true);
            let [x, y, z, w] = f.tangents[i];
            let [x, y, z] = pose.vector(1, f, i, [x, y, z], true);
            let tangent = [x, y, z, w];
            for lane in [&pos[..], &f.uvs[i], &normal, &tangent, &v] {
                bytes.extend(lane.iter().copied().flat_map(f32::to_le_bytes));
            }
        }
        for &i in f.triangles.iter().flatten() {
            ensure!(usize::from(i) < n, "UC1 waterfall fragment triangle index");
            indices.push(base + u32::from(i));
        }
    }
    ensure!(
        !bytes.is_empty() && !indices.is_empty() && has_color.into_iter().any(|x| x),
        "UC1 waterfall authored colors/geometry are empty"
    );
    let vertices = (bytes.len() / 60) as u32;
    let triangles = indices.len() / 3;
    let stream_end = bytes.len() as u32;
    bytes.extend(indices.into_iter().flat_map(u32::to_le_bytes));
    let images = file_images(p, reader, pass)?;
    let mips = images.each_ref().map(|(_, count)| *count);
    let code = wgsl(p, pass, vp, fp)?;
    let attributes = [
        (0, AttributeFormat::Float32x3),
        (12, AttributeFormat::Float32x2),
        (20, AttributeFormat::Float32x3),
        (32, AttributeFormat::Float32x4),
        (48, AttributeFormat::Float32x3),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (offset, format))| Attribute {
        location: i as u32,
        offset,
        format,
    })
    .collect();
    let mut bindings = vec![
        BindingLayout::Uniform {
            group: 0,
            binding: 0,
            size: 16,
        },
        BindingLayout::Uniform {
            group: 1,
            binding: 0,
            size: 17,
        },
    ];
    for unit in UNITS {
        let depth = unit == 12;
        bindings.push(BindingLayout::Texture {
            group: 1,
            binding: 1 + 2 * unit,
            dim: TextureKind::D2,
            sample: if depth {
                TextureSample::Depth
            } else {
                TextureSample::Float
            },
        });
        bindings.push(BindingLayout::Sampler {
            group: 1,
            binding: 2 + 2 * unit,
            comparison: depth,
        });
    }
    let blob = encode_package(
        &ProgramPackage {
            vertex: code.clone(),
            fragment: code,
            bindings,
            skin: None,
            streams: vec![VertexStream {
                stride: 60,
                attributes,
                bytes: [0, stream_end],
            }],
            vertex_count: vertices,
            indices: Some([stream_end, bytes.len() as u32]),
        },
        &bytes,
    )?;
    let fbase = fp + p.u32(fp + 16)? as usize;
    // Keep the two values from the authored inline forward-pass image.
    // The full PS3 object's distance-LOD fade dispatch is not replayed yet.
    let lod_lerp = [0x10a0, 0x10a4].map(|off| {
        p.u32(fbase + off)
            .map(|x| f32::from_bits(x.rotate_left(16)))
    });
    let [a, b] = lod_lerp;
    let lod_lerp = [a?, b?];
    let mut files: [String; 3] = Default::default();
    for (slot, (image, _)) in images.into_iter().enumerate() {
        files[slot] = upload(&image)?;
    }
    let package = upload(&blob)?;
    meshes[mi].groups[gi].fragments = 0..0;
    Ok(Some(Mounted {
        package,
        files,
        local,
        origin,
        lod_lerp,
        vertices,
        triangles,
        mips,
        entity: None,
    }))
}

impl Mounted {
    pub(crate) fn spec(
        &self,
        camera: &crysirror_scene::Camera,
        canvas: [u32; 2],
        t: f32,
        task_origin: glam::Vec3,
        registers: crate::render_settings::Uc1MistRegisters,
        sun: [f32; 4],
        shadows: [[f32; 4]; 6],
    ) -> Result<ProgramSpec> {
        use glam::{Mat4, Vec3};
        let [w, h] = canvas.map(|v| v as f32);
        ensure!(
            w > 0. && h > 0. && camera.orthographic.is_none(),
            "UC1 waterfall primary lens"
        );
        let e = camera.eye;
        let eye = [e[0], e[1], e[2], 1.];
        let view = Mat4::look_at_rh(
            Vec3::from(e),
            Vec3::from(camera.target),
            Vec3::from(camera.up),
        );
        let vp = camera.projection(w / h) * view;
        let model = Mat4::from_translation(self.origin - task_origin) * self.local;
        let g = model
            .to_cols_array()
            .into_iter()
            .chain(model.inverse().transpose().to_cols_array())
            .chain(vp.to_cols_array())
            .chain(eye)
            .chain([t, 0., 0., 0.])
            .chain(registers.direction)
            .chain(registers.tint);
        let [a, b] = self.lod_lerp;
        let f = [
            eye,
            [a, b, 0., 0.],
            [1. / w, 1. / h, -1. / w, -1. / h],
            sun,
            registers.direction,
            shadows[0],
            shadows[1],
            shadows[3],
            shadows[4],
            shadows[5],
            (-view.transpose().z_axis).to_array(),
            registers.light_scale,
            registers.ambient,
            registers.fog_range,
            registers.fog_color,
            registers.fog_density,
            [1., -1., 0., h],
        ];
        ensure!(
            g.clone().chain(f.into_iter().flatten()).all(f32::is_finite),
            "UC1 waterfall renderer constants"
        );
        let uniforms = vec![
            UniformData {
                group: 0,
                binding: 0,
                words: g.map(f32::to_bits).collect(),
            },
            UniformData {
                group: 1,
                binding: 0,
                words: f.into_iter().flatten().map(f32::to_bits).collect(),
            },
        ];
        let textures = UNITS
            .into_iter()
            .map(|unit| {
                let scene = match unit {
                    12 => Some(SceneTexture::NativeSunAtlasDepth),
                    14 => Some(SceneTexture::CameraDepthAlpha),
                    15 => Some(SceneTexture::NativeSunAtlasLookup),
                    _ => None,
                };
                TextureData {
                    group: 1,
                    binding: 1 + 2 * unit,
                    image: self.files.get(unit as usize).cloned(),
                    srgb: false,
                    fallback: [0.; 4],
                    scene,
                    bottom_up: unit < 3,
                }
            })
            .collect();
        let samplers = UNITS
            .into_iter()
            .map(|unit| {
                let edge = if unit >= 12 {
                    [Address::Clamp; 3]
                } else if unit == 0 {
                    [Address::Repeat; 3]
                } else {
                    [Address::Clamp, Address::Repeat, Address::Repeat]
                };
                let filter = if unit == 14 {
                    Filter::Nearest
                } else {
                    Filter::Linear
                };
                SamplerSpec {
                    group: 1,
                    binding: 2 + 2 * unit,
                    address: edge,
                    mag: filter,
                    min: filter,
                    mip: filter,
                    compare: (unit == 12).then_some(Compare::LessEqual),
                    anisotropy: 1,
                }
            })
            .collect();
        let spec = ProgramSpec {
            package: self.package.clone(),
            uniforms,
            textures,
            samplers,
            state: ProgramState {
                blend: Some([
                    BlendComponent {
                        src: Factor::SrcAlpha,
                        dst: Factor::OneMinusSrcAlpha,
                        op: BlendOp::Add,
                    },
                    BlendComponent {
                        src: Factor::Zero,
                        dst: Factor::OneMinusSrcAlpha,
                        op: BlendOp::Add,
                    },
                ]),
                write_mask: 7,
                depth_compare: Compare::LessEqual,
                depth_write: false,
                // PS3 sets BACK+CCW at 0x14f3bc..0x14f3d4; program
                // pipelines use CW front convention, so discard CW.
                cull: Cull::Front,
                depth_bias: 0,
                depth_bias_slope: 0.,
            },
            queue: 2980,
            shared: Vec::new(), skin: None,
        };
        spec.validate()?;
        Ok(spec)
    }
}
