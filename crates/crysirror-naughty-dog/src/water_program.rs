// SPDX-License-Identifier: MPL-2.0
//! A narrow, data-driven translation for the retail Shambhala river
//! programs. No extracted program or texture is embedded in the engine.
//! The original PPU binds the WaterDisp stream; shaders are read from the
//! active water body's own material and execute against this frame's buffers.
#[path="cascade_program.rs"]
mod cascade;
#[path="uc1_waterfall_sheet.rs"]
pub(crate) mod uc1_sheet;
use crate::mesh::Loaded;
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

const IO: &str = r#"struct InOut {
 @builtin(position) pos:vec4<f32>,
 @location(0) t0:vec4<f32>, @location(1) t1:vec4<f32>,
 @location(2) t2:vec4<f32>, @location(3) t3:vec4<f32>,
 @location(4) t4:vec4<f32>, @location(5) t5:vec4<f32>,
 @location(6) t6:vec4<f32>, @location(7) t7:vec4<f32> };
struct Globals {vp:mat4x4<f32>, eye_time:vec4<f32>, projection:vec4<f32>};
"#;
// Extra fields are used only by PM_COLLECTION fall materials, not WaterDisp calls.
fn cascade_io()->String {
    IO.replace("t7:vec4<f32> };","t7:vec4<f32>,@location(8) diffuse:vec4<f32> };")
      .replace("projection:vec4<f32>};","projection:vec4<f32>,tint:vec4<f32>,sun_dir:vec4<f32>,sun:vec4<f32>,ambient:vec4<f32>,light_scale:vec4<f32>,lod:vec4<f32>,view_z:vec4<f32>,fog_range:vec4<f32>,fog_height:vec4<f32>,fog_density:vec4<f32>,fog_color:vec4<f32>};")
}
fn hash(v: &[u8]) -> u64 {
    v.iter().fold(0xcbf29ce484222325, |a, x| {
        (a ^ u64::from(*x)).wrapping_mul(0x100000001b3)
    })
}
fn constant(v: [f32; 4]) -> Result<String> {
    ensure!(
        v.iter().all(|v| v.is_finite()),
        "water program constant is nonfinite"
    );
    Ok(format!(
        "vec4<f32>({:?},{:?},{:?},{:?})",
        v[0], v[1], v[2], v[3]
    ))
}
fn floats(p: &Loaded, offset: usize) -> Result<[f32; 4]> {
    Ok([
        p.f32(offset)?,
        p.f32(offset + 4)?,
        p.f32(offset + 8)?,
        p.f32(offset + 12)?,
    ])
}
fn xyz(j: usize) -> char {
    b"xyzw"[j] as char
}
fn vp_src(x: u32, d: u32, input: u32, const_id: u32, slot: usize,
    attribute: impl Fn(u32) -> Result<String>) -> Result<String> {
    let r = match x & 3 {
        1 => format!("r[{}]", (x >> 2) & 63),
        2 => attribute(input)?,
        3 => format!("c{const_id}"),
        _ => bail!("unsupported vertex operand"),
    };
    let sw = (0..4)
        .map(|j| xyz(((x >> (14 - j * 2)) & 3) as usize))
        .collect::<String>();
    let mut src = format!("({r}).{sw}");
    if d >> (21 + slot) & 1 != 0 {
        src = format!("abs({src})")
    }
    if x >> 16 & 1 != 0 {
        src = format!("(-{src})")
    }
    Ok(src)
}
const VP_FALL_A:u64=0xd4dc7e7ec45adf94;
const VP_FALL_B:u64=0xb39120941714a794;
// The low-bandwidth courtyard variant has five file samplers, not six.
// Shader 303 interchanges the environment cube and 2D texture units.
const FP_COURT_FALL:u64=0x578c37798983f3a1;
const FP_COURT_LOW:u64=0x0eba831063021c94;
fn water_cube(key:u64)->usize { if matches!(key, 0xdb0a8e6a4c6db653|FP_COURT_FALL) {3}else{4} }
const FP_FALL_A:u64=0x04046eace1462f72;
const FP_FALL_B:u64=0x9478738a9f00d9d5;

fn vertex(p: &Loaded, v: usize, material: usize, wave:Option<WaveProfile>) -> Result<String> {
    let base = v + p.u32(v + 16)? as usize;
    let n = p.u16(v)? as usize;
    let key=hash(p.data.get(base..base + 16*n).context("water VP bounds")?);
    let fall=matches!(key, VP_FALL_A | VP_FALL_B);
    ensure!(
        matches!(
            (n,key),
            (57, 0xc60b89dd167cc6a8) | (59, 0x8c6e77a128db695c) | (58,VP_FALL_A) | (61,VP_FALL_B)
        ),
        "unrecognized river vertex program"
    );
    let io = if fall {cascade_io()} else {IO.to_owned()};
    let mut s = format!(
        "{io}\n@group(0) @binding(0) var<uniform> g:Globals;\n@vertex fn vs_main(@location(0) pos:vec3<f32>, @location(1) normal:vec3<f32>, @location(2) tangent:vec3<f32>, @location(3) binormal:vec3<f32>, @location(4) flow:vec4<f32>, @location(5) uv:vec2<f32>, @location(6) uv2:vec2<f32>)->InOut{{\n"
    );
    if let Some(wave)=wave {
        ensure!(!fall,"PM mesh is not a WaterDisp stream");
        s=s.replace("@location(0) pos:","@location(0) rest_pos:")
            .replace("@location(1) normal:","@location(1) rest_n:")
            .replace("@location(2) tangent:","@location(2) wave_source:")
            .replace("@location(3) binormal:","@location(3) wave_grad:")
            .replace("flow:vec4<f32>","source_flow:vec4<f32>")
            .replace("uv2:vec2<f32>)","uv2:vec2<f32>,@location(7) wave_mix:f32)");
        let shape=constant([wave.amp[0],wave.amp[1],wave.amp[2],wave.frequency])?;
        let foam=constant([wave.balance[0],wave.balance[1],wave.balance[2],wave.foam_gain])?;
        let phase=constant([wave.spatial, wave.foam_multiplier, 0.,0.])?;
        s+=&format!("let shape={shape};let foam_cfg={foam};let phase_cfg={phase};");
        // Retail type-4 SPU 0x1758: a traveling wave, two surface
        // derivatives, and the rotation taking world up to the authored normal.
        // Evaluate per source vertex before the unchanged material VP. No
        // per-frame mesh allocation or generic displacement of flat water.
        s+=r#"
let angle=wave_grad.x*phase_cfg.x+g.eye_time.w*shape.w;
let wave_sc=wave_source.z*vec2<f32>(sin(angle),cos(angle));
let amp=shape.xyz*vec3<f32>(wave_source.x,1.,wave_source.y);
let delta=amp*wave_sc.yxy; let deriv=amp*vec3<f32>(-wave_sc.x,wave_sc.y,-wave_sc.x);
let pos=rest_pos+delta;
let tangent=vec3<f32>(1.,0.,0.)+wave_grad.y*deriv;
let binormal=vec3<f32>(0.,0.,1.)+wave_grad.z*deriv;
let q=normalize(vec4<f32>(rest_n.z,0.,-rest_n.x,1.+rest_n.y));
let dn=cross(binormal,tangent);let qn=cross(q.xyz,dn);
let normal=dn+2.*(q.w*qn+cross(q.xyz,qn));
let foam=source_flow.z*((1.-wave_mix)+wave_mix*phase_cfg.y*(foam_cfg.w+dot(foam_cfg.xyz,delta)));
let flow=vec4<f32>(source_flow.xy,foam,source_flow.w);
"#;
    }
    s += "var r:array<vec4<f32>,64>;var o:array<vec4<f32>,16>;let vp=transpose(g.vp); let c0=vp[0];let c1=vp[1];let c2=vp[2];let c3=vp[3];let c4=vec4<f32>(1.,0.,0.,0.);let c5=vec4<f32>(0.,1.,0.,0.);let c6=vec4<f32>(0.,0.,1.,0.);let c22=vec4<f32>(g.eye_time.w);\n";
    if fall {
        // PM_COLLECTION attribute 0x03 includes the signed tangent W.
        s=s.replace("@location(2) tangent:vec3<f32>", "@location(2) tangent4:vec4<f32>");
        s += "let c8=c4; let c9=c5;let c10=c6;let c16=c0;let c17=c1;let c18=c2;let c19=c3;let c20=vec4<f32>(g.eye_time.xyz,1.);";
        if key==VP_FALL_A {s+="let c467=g.tint;";} else {s+="let c466=g.tint;let c467=g.sun_dir;";}
    } else {s+="let tangent4=vec4<f32>(tangent,1.);";}
    let count = p.u32(v + 20)? as usize;
    ensure!(count == match key {VP_FALL_A=>2, VP_FALL_B=>1,_=>3}, "water VP inline bank");
    let vals = (v + 24 + 4 * count + 15) & !15;
    for i in 0..count {
        s += &format!(
            "let c{}={};\n",
            p.u32(v + 24 + 4 * i)?,
            constant(floats(p, vals + i * 16)?)?
        )
    }
    let table = p.ptr(material + 20)?;
    let parameters = p.ptr(material + 28)?;
    for j in 0..p.u16(material + 10)? as usize {
        let row = table + 16 * j;
        if p.u16(row + 6)? == 2 {
            let reg = p.u16(row)?;
            let expr = constant(floats(p, parameters + p.u32(row + 8)? as usize)?)?;
            s += &format!("let c{reg}={expr};\n");
        }
    }
    emit_water_vertex_ops(p, base, n, &mut s)?;
    if fall {s+="return InOut(o[0],o[7],o[8],o[9],o[10],o[11],o[12],o[13],o[14],o[1]);}";}
    else {s+="return InOut(o[0],o[7],o[8],o[9],o[10],o[11],o[12],o[13],o[14]);}";}
    Ok(s)
}
/// Emit the shared RSX vertex instruction subset. Callers supply
/// the vertex stream and the register bank for their own original material.
pub(crate) fn emit_water_vertex_ops(p: &Loaded, base: usize, n: usize, s: &mut String) -> Result<()> {
    emit_rsx_vertex_ops(p, base, n, s, |input| Ok(match input {
        0 => "vec4<f32>(pos,1.)",
        1 => "vec4<f32>(uv,0.,1.)",
        2 => "vec4<f32>(normal,1.)",
        3 => "tangent4",
        4 => "flow",
        5 => "vec4<f32>(uv2,0.,1.)",
        13 => "vec4<f32>(binormal,1.)",
        _ => bail!("unsupported WaterDisp vertex attribute {input}"),
    }.into()))
}

pub(crate) fn emit_rsx_vertex_ops(p: &Loaded, base: usize, n: usize, s: &mut String,
    attribute: impl Fn(u32) -> Result<String>) -> Result<()> {
    for i in 0..n {
        let k = base + 16 * i;
        let (a, b, c, d) = (p.u32(k)?, p.u32(k + 4)?, p.u32(k + 8)?, p.u32(k + 12)?);
        let bits = [
            (b & 255) << 9 | c >> 23,
            c >> 6 & 0x1ffff,
            (c & 63) << 11 | d >> 21,
        ];
        let op = b >> 22 & 31;
        let scalar = b >> 27;
        let src = |j: usize| vp_src(bits[j], a, b >> 8 & 15, b >> 12 & 1023, j, &attribute);
        if op != 0 {
            let x = src(0)?;
            let y = || src(1);
            let z = || src(2);
            let e = match op {
                1 => x,
                2 => format!("({x}*{})", y()?),
                3 => format!("({x}+{})", z()?),
                4 => format!("fma({x},{},{})", y()?, z()?),
                5 => format!("vec4<f32>(dot(({x}).xyz,({}).xyz))", y()?),
                6 => format!("vec4<f32>(dot(vec4<f32>(({x}).xyz,1.),{}))", y()?),
                10 => format!("max({x},{})",y()?),
                14 => format!("fract({x})"),
                15 => format!("floor({x})"),
                _ => bail!("unsupported water VP op {op}"),
            };
            *s += &format!("let a{i}={e};\n");
        }
        if scalar != 0 {
            let x = src(2)?;
            let e = match scalar {
                2 => format!("1.0/({x}).x"),
                4 => format!("inverseSqrt(abs(({x}).x))"),
                15 => format!("sin(({x}).x)"),
                16 => format!("cos(({x}).x)"),
                _ => bail!("unsupported water VP scalar {scalar}"),
            };
            *s += &format!("let b{i}=vec4<f32>({e});\n");
        }
        for (is_vec, opc, tmp, mask_top) in [
            (true, op, a >> 15 & 63, 16),
            (false, scalar, d >> 7 & 63, 20),
        ] {
            if opc == 0 {
                continue;
            }
            let var = if is_vec { "a" } else { "b" };
            let dst = d >> 2 & 31;
            for j in 0..4 {
                if d >> (mask_top - j) & 1 != 0 {
                    let l = xyz(j);
                    if tmp != 63 {
                        *s += &format!("r[{tmp}].{l}={var}{i}.{l};");
                    }
                    if (a >> 30 & 1 != 0) == is_vec && dst != 31 {
                        ensure!(dst <= 14, "water VP output {dst}");
                        *s += &format!("o[{dst}].{l}={var}{i}.{l};");
                    }
                }
            }
            s.push('\n');
        }
    }
    Ok(())
}
pub(crate) fn water_fp_source(v: u32, dst: u32, j: usize, konst: &str,
    input: impl FnOnce(u8) -> Result<String>) -> Result<String> {
    let mut x = match v & 3 {
        0 => format!(
            "{}[{}]",
            if v >> 8 & 1 != 0 { "h" } else { "r" },
            (v >> 2) & 63
        ),
        1 => input(((dst >> 13) & 15) as u8)?,
        2 => konst.to_owned(),
        _ => bail!("unsupported river FP operand"),
    };
    let sw = (0..4)
        .map(|l| xyz(((v >> (9 + 2 * l)) & 3) as usize))
        .collect::<String>();
    x = format!("({x}).{sw}");
    if v >> (if j == 0 { 29 } else { 18 }) & 1 != 0 {
        x = format!("abs({x})");
    }
    if v >> 17 & 1 != 0 {
        x = format!("(-{x})");
    }
    Ok(x)
}

pub(crate) fn water_fp_expression(opcode: u32, texture: u8, x: &str,
    src: impl Fn(usize) -> Result<String>, lookup: impl FnOnce(u8, &str) -> Result<String>,
) -> Result<String> {
    let y = || src(1);
    let z = || src(2);
    Ok(match opcode {
        1 => x.to_owned(),
        2 => format!("({x}*{})", y()?),
        3 => format!("({x}+{})", y()?),
        4 => format!("fma({x},{},{})", y()?, z()?),
        5 => format!("vec4<f32>(dot(({x}).xyz,({}).xyz))", y()?),
        6 => format!("vec4<f32>(dot({x},{}))",y()?),
        8 => format!("min({x},{})", y()?),
        9 => format!("max({x},{})", y()?),
        12 => format!("select(vec4<f32>(0.),vec4<f32>(1.),{x}<={})", y()?),
        13 => format!("select(vec4<f32>(0.),vec4<f32>(1.),{x}>{})", y()?),
        16 => format!("fract({x})"),
        17 => format!("floor({x})"),
        0x17 => lookup(texture, x)?,
        0x1a => format!("vec4<f32>(1./({x}).x)"),
        0x1b => format!("vec4<f32>(inverseSqrt(abs(({x}).x)))"),
        0x1c => format!("vec4<f32>(exp2(({x}).x))"),
        0x1d => format!("vec4<f32>(log2(abs(({x}).x)))"),
        0x39 => format!("vec4<f32>(normalize(({x}).xyz),1.)"),
        0x3a => format!("({x}/({}).x)", y()?),
        0x3b => format!("({x}*inverseSqrt(abs(({}).x)))",y()?),
        _ => bail!("unsupported native water FP opcode {opcode}"),
    })
}

pub(crate) fn store_water_fp(s: &mut String, mut e: String, ins: usize, [dst, a, b, _]: [u32;4]) -> Result<()> {
    match (b >> 28) & 7 {
        0 => (),
        1 => e = format!("(({e})*2.)"),
        5 => e = format!("(({e})*.5)"),
        6 => e=format!("(({e})*.25)"),
        k => bail!("river FP scale {k}"),
    }
    if dst >> 31 != 0 {
        e = format!("clamp({e},vec4<f32>(0.),vec4<f32>(1.))");
    }
    if dst >> 7 & 1 != 0 || dst >> 22 & 3 == 1 {
        e = format!("quantizeToF16({e})");
    }
    *s += &format!("let t{ins}={e};\n");
    let idx = (dst >> 1) & 63;
    for j in 0..4 {
        if dst >> (9 + j) & 1 == 0 {
            continue;
        }
        let l = xyz(j);
        let pred = (a >> 18) & 7;
        let cl = xyz(((a >> (21 + j * 2)) & 3) as usize);
        if pred != 7 {
            let cmp = match pred {
                2 => "==",
                5 => "!=",
                _ => bail!("unsupported native water predicate {pred}"),
            };
            *s += &format!("if cc.{cl}{cmp}0. {{");
        }
        if dst >> 30 & 1 == 0 {
            *s += &format!(
                "{}[{idx}].{l}=t{ins}.{l};",
                if dst >> 7 & 1 != 0 { "h" } else { "r" }
            );
        }
        if dst >> 8 & 1 != 0 {
            *s += &format!("cc.{l}=t{ins}.{l};");
        }
        if pred != 7 {
            s.push('}');
        }
    }
    s.push('\n');
    Ok(())
}

fn fragment(p: &Loaded, fp: usize, pass: usize) -> Result<String> {
    let base = fp + p.u32(fp + 16)? as usize;
    let length = p.u32(fp)? as usize;
    let code = p.data.get(base..base + length).context("water FP bounds")?;
    let fall=matches!(hash(code),FP_FALL_A|FP_FALL_B);
    ensure!(
        matches!(
            hash(code),
            0xc247853a9d7b74d4 | 0x8c6c808be06bea30 | 0xdb0a8e6a4c6db653 | FP_COURT_FALL | FP_COURT_LOW | FP_FALL_A | FP_FALL_B
        ),
        "unrecognized river fragment program"
    );
    let cube=water_cube(hash(code)) as u8;
    // Patch offsets are 16-byte slots in the FP program, not material-table
    // binding numbers. Vertex and fragment constants can have the same index.
    let names = crate::rsx::binding_names(p, pass)?;
    let tab = p.ptr(pass + 20)?;
    let mut patch = BTreeMap::new();
    for (i, name) in names.iter().enumerate() {
        let row = tab + i * 16;
        let reg = p.u16(row)? as usize;
        let class = p.u16(row + 6)?;
        if !(0x100..=0x102).contains(&class) {
            continue;
        }
        let expr = match class {
            0x102 => constant(floats(p, p.ptr(pass + 28)? + p.u32(row + 8)? as usize)?)?,
            _ => match name.as_str() {
                "g_vCameraPosition" => "vec4<f32>(g.eye_time.xyz,1.)".into(),
                "g_vScreenSizeParam" => "vec4<f32>(1./dim.x,1./dim.y,-1./dim.x,-1./dim.y)".into(),
                // Our opaque target is linear FP16, not packed RGBM; its
                // load below returns alpha=1, so the decode multiplier is 1.
                "g_rgbmMultipliers" => "vec4<f32>(1.,1.,1.,0.)".into(),
                // See T11 below: no disturbance is injected by an empty
                // character field, independently of its texture coordinates.
                "g_vInteractiveBumpPos" => "vec4<f32>(0.,0.,0.,1.)".into(),
                _ if fall => match name.as_str() {
                    "g_vViewport"=>"vec4<f32>(0.,-dim.y,1./dim.x,-1./dim.y)",
                    "g_screenViewParameter"=>"vec4<f32>(g.projection.x/g.projection.z,-g.projection.y/g.projection.z,0.,0.)",
                    "g_leGameLightDatabase.dirLightArray[0].color"=>"g.sun",
                    "g_leGameLightDatabase.dirLightArray[0].directionVector"=>"g.sun_dir",
                    "g_vLodLerp"=>"g.lod","g_worldToViewMatrixZ"=>"g.view_z",
                    "g_particleAmbient"=>"g.ambient","g_particleLightScale"=>"g.light_scale",
                    "g_fogColorInfo"=>"g.fog_color","g_fogRangeInfo"=>"g.fog_range",
                    "g_fogHeightRangeInfo"=>"g.fog_height","g_fogDensityInfo"=>"g.fog_density",
                    // The program samples resolved visibility, not the RSX shadow atlas.
                    // Native projected shadow coordinates are dead in the host variant.
                    _ if name.starts_with("g_shadowParameters[")=>"vec4<f32>(1.)",
                    _ =>bail!("unsupported waterfall global {name}"),
                }.into(),
                _ => bail!("unsupported water FP global {name}"),
            },
        };
        ensure!(
            reg < p.u32(fp + 20)? as usize,
            "river FP constants out of range"
        );
        let index = fp + p.u32(fp + 24 + 4 * reg)? as usize;
        let n = p.u16(index)? as usize;
        ensure!(n <= 128, "river FP constant patch count");
        for k in 0..n {
            patch.insert(16 * p.u16(index + 2 + 2 * k)? as usize, expr.clone());
        }
    }
    let mut s = if fall {cascade_io()} else {IO.to_owned()};
    s += "\n@group(1) @binding(0) var<uniform> g:Globals;\n@group(1) @binding(7) var wrap:sampler;\n@group(1) @binding(8) var screen:sampler;\n";
    for unit in [0, 1, 2, 3, 4, 5, 13, 14] {
        let slot = if unit <= 5 { unit + 1 } else { unit };
        s += &format!("@group(1) @binding({slot}) var tex{unit}:texture_2d<f32>;\n");
    }
    s += r#"
fn cubemap(d:vec3<f32>)->vec4<f32>{
 let a=abs(d);var face:u32;var st:vec2<f32>;
 if a.x>=a.y && a.x>=a.z {face=select(1u,0u,d.x>=0.);st=vec2<f32>(select(d.z,-d.z,d.x>=0.),-d.y)/max(a.x,1e-8);}
 else if a.y>=a.z{face=select(3u,2u,d.y>=0.);st=vec2<f32>(d.x,select(-d.z,d.z,d.y>=0.))/max(a.y,1e-8);}
 else {face=select(5u,4u,d.z>=0.);st=vec2<f32>(select(-d.x,d.x,d.z>=0.),-d.y)/max(a.z,1e-8);}
 let size=f32(textureDimensions(tex4).x)/3.;let uv=clamp(st*.5+.5,vec2<f32>(.5/size),vec2<f32>(1.-.5/size));
 return textureSampleLevel(tex4,screen,(vec2<f32>(f32(face%3u),f32(face/3u))+uv)/vec2<f32>(3.,2.),0.);
}
fn depth_at(uv:vec2<f32>)->vec4<f32>{
 // ReversedDepth is bottom-row first, like this program's WPOS after the
 // native screen transform. Native PrimaryDepthBuffer.a is metric view Z.
 let dims=vec2<i32>(textureDimensions(tex14));let q=clamp(vec2<i32>(uv*vec2<f32>(dims)),vec2<i32>(0),dims-1);
 let z=1.-textureLoad(tex14,q,0).r;let m=g.projection;let meters=(m.y-z*m.w)/(m.x-z*m.z);
 return vec4<f32>(meters);
}
@fragment fn fs_main(i:InOut)->@location(0) vec4<f32>{
 let dim=vec2<f32>(textureDimensions(tex13));let p=i.pos;
 var r:array<vec4<f32>,64>;var h:array<vec4<f32>,64>;var cc=vec4<f32>(0.);
"#;
    if cube != 4 {
        s = s
            .replace("Dimensions(tex4)", "Dimensions(tex3)")
            .replace("SampleLevel(tex4,", "SampleLevel(tex3,");
    }
    if fall {
        let start=s.find("fn cubemap").context("shader preamble")?;
        s.truncate(start);
        s+=&crysirror_shaders::program_surface_sun();
        s+=r#"

fn depth_tap(pos:vec4<f32>)->vec4<f32>{
 let d=vec2<i32>(textureDimensions(tex14));
 let q=clamp(vec2<i32>(i32(pos.x),d.y-1-i32(pos.y)),vec2<i32>(0),d-1);
 let z=clamp(1.-textureLoad(tex14,q,0).r,0.,1.);
 let u=u32(round(z*16777215.0));
 // In the native packed target the significance descends W,X,Y.
 return vec4<f32>(f32((u>>8u)&255u),f32(u&255u),0.,f32((u>>16u)&255u))/255.;
}
@fragment fn fs_main(i:InOut)->@location(0) vec4<f32>{
 let dim=vec2<f32>(textureDimensions(tex14));let p=i.pos;
 var r:array<vec4<f32>,64>;var h:array<vec4<f32>,64>;var cc=vec4<f32>(0.);
"#;
    }
    // Opt-in evidence taps in the user's original programs. Nothing is
    // evaluated or rendered in normal play. Background influences are
    // measured in linear HDR, before exposure and display transfer.
    let probe = std::env::var("ND_DIAG_WATER_SIGNAL").ok();
    let reading=probe.as_deref().and_then(|s|s.split_once(':')).filter(|(family,_)|*family==if fall{"fall"}else{"river"}).map(|(_,k)|k);
    if reading.is_some(){s+="var sampled=vec4<f32>(0.);var sampled_first=vec4<f32>(0.);var d_first=vec4<f32>(0.);var d_last=vec4<f32>(0.);var layers=vec4<f32>(0.);\n";}
    // Trace a live register *after* an original instruction. The mode is
    // bounded at parse time, cannot inject WGSL, and does not modify normal draws.
    let reg_probe=reading.and_then(|k|k.strip_prefix("reg-")).and_then(|spec|{
        let (pc,reg)=spec.split_once('-')?;
        let i=usize::from_str_radix(pc,16).ok()?;
        let (ty,n)=reg.split_at_checked(1)?;
        let j:usize=n.parse().ok()?;
        match (ty,j<64,i<length) {("H",true,true)=>Some((i,'h',j)),("R",true,true)=>Some((i,'r',j)),_=>None}
    });
    let mut taps=0;let mut ztaps=0;
    let mut at = 0usize;
    loop {
        ensure!(at + 16 <= length, "unterminated water FP");
        let ins = at;
        let mut w = [0; 4];
        for (j, x) in w.iter_mut().enumerate() {
            *x = p.u32(base + at + j * 4)?.rotate_left(16);
        }
        let [dst, a, b, c] = w;
        let opcode = (dst >> 24) & 63;
        let regs = [a, b, c];
        at += 16;
        let mut konst = String::new();
        if regs.iter().any(|v| v & 3 == 2) {
            ensure!(at + 16 <= length, "missing water FP constant");
            let mut val = [0.; 4];
            for (j, x) in val.iter_mut().enumerate() {
                *x = f32::from_bits(p.u32(base + at + 4 * j)?.rotate_left(16))
            }
            konst = if let Some(x) = patch.get(&at) {
                x.clone()
            } else {
                constant(val)?
            };
            at += 16;
        }
        if matches!(opcode, 0x3d | 0x3e) {
            if dst & 1 != 0 {
                break;
            }
            continue;
        }
        let src = |j: usize| water_fp_source(regs[j], dst, j, &konst, |input| match input {
            0 => Ok("p".into()),
            1 if fall => Ok("i.diffuse".into()),
            u @ 4..=11 => Ok(format!("i.t{}", u - 4)),
            bad => bail!("unsupported river FP input {bad}"),
        });
        let x = src(0)?;
        let mut e = water_fp_expression(opcode, ((dst >> 17) & 15) as u8, &x, src, |unit, x| {
            Ok(match unit {
                11 if fall =>"depth_tap(p)".into(),
                12 if fall =>"vec4<f32>(surface_sun_visibility(i.t2.xyz,i.t3.xyz))".into(),
                u if u == cube => format!("cubemap(({x}).xyz)"),
                unit @ 0..=5 => format!("textureSample(tex{unit},wrap,({x}).xy)"),
                11 => "vec4<f32>(0.5,0.5,0.5,0.)".into(),
                13 => format!(
                    "vec4<f32>(textureSampleLevel(tex13,screen,vec2<f32>(({x}).x,1.-({x}).y),0.).rgb,1.)"
                ),
                14 => format!("depth_at(({x}).xy)"),
                u => bail!("unknown river texture {u}"),
            })
        })?;
        if reading.is_some() && opcode==0x17 {
            let unit=(dst>>17)&15;
            if unit==13 && !fall{
                taps+=1;
                let measured=if reading==Some("sample-uv") {format!("vec4<f32>(({x}).xy,0.,1.)")}else{e.clone()};
                s+=&format!("sampled={measured};\n");
                if taps==1 {s+="sampled_first=sampled;\n";}
                if reading==Some("zero-bg") {e="vec4<f32>(0.,0.,0.,1.)".into();}
                if reading==Some("unit-bg") {e="vec4<f32>(1.)".into();}
            }
            if unit==14 && !fall {ztaps+=1;s+=&format!("d_last={e};\n");if ztaps==1{s+="d_first=d_last;\n";}}
        }
        store_water_fp(&mut s, e, ins, w)?;
        if reading.is_some() && !fall && hash(code)==0xc247853a9d7b74d4 {
            if ins==0x6e0{s+="layers.x=h[3].x;layers.y=r[1].w;\n";}
            if ins==0xc60{s+="layers.z=h[0].x;layers.w=h[2].w;\n";}
        }
        if let Some((offset,ty,j))=reg_probe && offset==ins {
            s+=&format!("sampled={ty}[{j}];\n");
        }
        if dst & 1 != 0 {
            break;
        }
    }
    if reg_probe.is_some(){s+="return vec4<f32>(sampled.xyz,1.);}";return Ok(s);}
    s += match reading {
        Some("black")=>"return vec4<f32>(0.,0.,0.,h[0].w);}",
        Some("white")=>"return vec4<f32>(1.,1.,1.,h[0].w);}",
        Some("alpha")=>"return vec4<f32>(h[0].www,1.);}",
        Some("color")=>"return vec4<f32>(h[0].xyz,1.);}",
        Some("sample")|Some("sample-uv")=>"return vec4<f32>(sampled.xyz,1.);}",
        Some("sample-first")=>"return vec4<f32>(sampled_first.xyz,1.);}",
        Some("depth")=>"return vec4<f32>(d_first.w,d_last.w,layers.y,1.);}",
        Some("layers")=>"return vec4<f32>(layers.x,layers.z,layers.w,1.);}",
        Some("color-mask") if fall=>"return vec4<f32>(i.t1.xyz,1.);}",
        Some("depth-raw") if fall=>"return vec4<f32>(i.t2.w,depth_tap(p).x,1./p.w,1.);}",
        _=>"return h[0];}"
    };
    Ok(s)
}
use crysirror_core::service::AssetReader;
use crysirror_scene::program::*;
use serde_json::{Value, json};
#[derive(Clone, Copy)]
struct WaveProfile {
    spatial:f32, frequency:f32, amp:[f32;3], balance:[f32;3], foam_gain:f32, foam_multiplier:f32,
}
#[derive(Clone, Copy)]
pub(crate) struct SurfaceProfile {
    pub(crate) uv_scale: f32,
    static_wave_gain: Option<f32>,
    dynamic: Option<WaveProfile>,
}
pub(crate) fn surface_profiles(raw: &[u8]) -> Result<Vec<SurfaceProfile>> {
    let mut dc = crate::dc::Dc::default();
    dc.load(crate::dc::sid("water-parameters"), raw)?;
    let base = *dc
        .symbols
        .get(&0x422d70be)
        .context("native water parameter array")?;
    ensure!(dc.mem.u32(base)? == 1, "water profile version");
    let n = dc.mem.u32(base + 4)?;
    ensure!(n <= 30, "water profile count");
    (0..n).map(|j| {
        let p = base + j * 1076;
        // WaterMgr 0x84fcb8 builds the 0x1070 SPU job for type 4. With the
        // wave job enabled but zero XYZ wave displacement, the output stream
        // is static. Other profiles are not represented by this reduction.
        let wave_enabled=dc.mem.u32(p+76)? !=0 && dc.mem.u32(p+208)?==0 && dc.mem.u32(p+724)?==0;
        let amp=[dc.mem.f32(p+112)?,dc.mem.f32(p+116)?,dc.mem.f32(p+120)?];
        let flat=amp==[0.;3];
        let gain=dc.mem.f32(p+144)?;
        Ok(SurfaceProfile { uv_scale: dc.mem.f32(p+24)?,
            static_wave_gain: (wave_enabled&&flat).then_some(gain),
            dynamic: (wave_enabled&&!flat).then_some(WaveProfile {amp, spatial:dc.mem.f32(p+80)?,
                frequency:dc.mem.f32(p+92)?,balance:[dc.mem.f32(p+132)?,dc.mem.f32(p+136)?,dc.mem.f32(p+140)?],
                foam_gain:gain,foam_multiplier:dc.mem.f32(p+148)?}) })
    }).collect()
}
struct Installed {
    unit: u32,
    fall: bool,
    package: String,
    tex: [String; 6],
    srgb: [bool; 6],
    write_mask:u8,
    entity: Option<u32>,
}
#[derive(Default)]
pub(crate) struct State {
    draws: Vec<Installed>,
    images: BTreeMap<u32, String>,
    profiles: Vec<SurfaceProfile>,
}
impl State {
    pub fn clear(&mut self, world: &mut Vec<Value>) {
        for draw in self.draws.drain(..) {
            if let Some(id) = draw.entity {
                world.push(json!({"op":"despawn","id":id}));
            }
        }
    }
    pub fn load(
        &mut self,
        p: &Loaded,
        reader: &dyn AssetReader,
        params: impl FnOnce() -> Result<Vec<u8>>,
        mut upload: impl FnMut(&[u8]) -> Result<String>,
    ) -> Result<Vec<u32>> {
        let Some(w) = p.directory.items.iter().find(|a| a.kind == "WATER_DATA") else {
            return Ok(vec![]);
        };
        let Some(t) = p
            .directory
            .items
            .iter()
            .find(|a| a.kind == "MATERIAL_TABLE_1")
        else {
            return Ok(vec![]);
        };
        let (w, t) = (w.payload_offset as usize, t.payload_offset as usize);
        let count = p.u32(w + 4)? as usize;
        ensure!(count <= 1024, "water unit count");
        if count == 0 {
            return Ok(vec![]);
        }
        let records = p.ptr(w + 8)?;
        let mut owners = BTreeMap::new();
        let nm = p.u32(t + 12)? as usize;
        ensure!(nm <= 65536, "material count");
        let mt = p.ptr(t + 32)?;
        for i in 0..nm {
            let m = p.ptr(mt + 4 * i)?;
            owners.insert(p.u32(m + 20)?, m);
        }
        let mut added = vec![];
        let mut params = Some(params);
        for j in 0..count {
            let r = records + 112 * j;
            let unit = p.u32(r + 12)?;
            if p.u32(r + 16)? != 4 || self.draws.iter().any(|x| x.unit == unit) {
                continue;
            }
            let Some(&m) = owners.get(&p.u32(r + 4)?) else {
                continue;
            };
            let pass = p.ptr(p.ptr(p.ptr(m + 16)?)? + 16)?;
            let index = p.u16(pass)? as usize;
            ensure!(index < p.u32(t + 8)? as usize, "water program table index");
            let shader = crate::rsx::shader_record(p, t, index)?;
            let (v, f) = (p.ptr(shader + 8)?, p.ptr(shader + 12)?);
            let bytes = f + p.u32(f + 16)? as usize;
            let n = p.u32(f)? as usize;
            let fp_hash = hash(p.data.get(bytes..bytes + n).context("water FP extent")?);
            if !matches!(
                fp_hash,
                0xc247853a9d7b74d4 | 0x8c6c808be06bea30 | 0xdb0a8e6a4c6db653 | FP_COURT_FALL | FP_COURT_LOW
            ) {
                continue;
            }
            ensure!(
                matches!(p.u16(pass + 32)?, 0x7380 | 0xf380)
                    && p.u32(pass + 44)? == 0x80068006
                    && p.u32(pass + 48)? == 0x03020303
                    && p.u32(pass + 52)? == 0x03020303,
                "unsupported water blend"
            );
            if self.profiles.is_empty() {
                self.profiles = surface_profiles(&params.take().context("missing water profile table")?()?)?;
            }
            let profile = *self
                .profiles
                .get(p.u32(r + 8)? as usize)
                .context("river UV scale profile")?;
            let (nv, nt) = (p.u32(r + 68)?, p.u32(r + 72)?);
            ensure!(
                nv > 0 && nv <= 65536 && nt > 0 && nt <= 262144,
                "water draw counts"
            );
            let stride=if profile.dynamic.is_some(){84}else{80};
            let mut bin = Vec::with_capacity((stride * nv + 12 * nt) as usize);
            let (vb, ib) = (p.ptr(r + 76)?, p.ptr(r + 80)?);
            for j in 0..nv as usize {
                let o = vb + 40 * j;
                let raw: &[u8; 40] = p.data.get(o..o + 40).context("water vertex")?.try_into()?;
                let mut a = crate::water::SurfaceVertex::unpack(raw, [0.;3], profile.uv_scale);
                if let Some(gain) = profile.static_wave_gain {
                    // Unlike the type-1/3/5 fast path, type 4 combines the
                    // foam and wave controls. Byte 27 is not padding.
                    a.flow_mask[2] *= 1. + (raw[27] as f32 / 128.) * (gain - 1.);
                    a.normal = glam::Vec3::from_array(a.normal).normalize_or_zero().to_array();
                }
                if profile.dynamic.is_some(){
                    let signed=|i:usize|f32::from(i16::from_be_bytes([raw[i],raw[i+1]]));
                    a.tangent=[signed(12)/16384.,signed(14)/16384.,signed(18)/16384.];
                    a.bitangent=[signed(20)/32768.,signed(22)/32768.,signed(24)/32768.];
                }
                for fs in [
                    &a.position[..],
                    &a.normal,
                    &a.tangent,
                    &a.bitangent,
                    &a.flow_mask,
                    &a.primary_uv,
                    &a.detail_uv,
                ] {
                    for v in fs {
                        bin.extend(v.to_le_bytes())
                    }
                }
                if profile.dynamic.is_some(){bin.extend((raw[27] as f32/128.).to_le_bytes());}
            }
            for j in 0..3 * nt as usize {
                let ix = u32::from(p.u16(ib + 2 * j)?);
                ensure!(ix < nv, "water index");
                bin.extend(ix.to_le_bytes());
            }
            use AttributeFormat::{Float32x2 as X2, Float32x3 as X3, Float32x4 as X4};
            let mut attrs:Vec<_> = [
                (0, X3),
                (12, X3),
                (24, X3),
                (36, X3),
                (48, X4),
                (64, X2),
                (72, X2),
            ]
            .into_iter()
            .enumerate()
            .map(|(j, (offset, format))| Attribute {
                location: j as u32,
                offset,
                format,
            })
            .collect();
            if profile.dynamic.is_some(){attrs.push(Attribute{location:7,offset:80,format:AttributeFormat::Float32x1});}
            let mut bindings = vec![
                BindingLayout::Uniform {
                    group: 0,
                    binding: 0,
                    size: 6,
                },
                BindingLayout::Uniform {
                    group: 1,
                    binding: 0,
                    size: 6,
                },
            ];
            for binding in [1, 2, 3, 4, 5, 6, 13, 14].into_iter().filter(|&slot|slot!=6 || fp_hash!=FP_COURT_LOW) {
                bindings.push(BindingLayout::Texture {
                    group: 1,
                    binding,
                    dim: TextureKind::D2,
                    sample: TextureSample::Float,
                });
            }
            for binding in [7, 8] {
                bindings.push(BindingLayout::Sampler {
                    group: 1,
                    binding,
                    comparison: false,
                });
            }
            let pkg = encode_package(
                &ProgramPackage {
                    vertex: vertex(p, v, pass,profile.dynamic)?,
                    fragment: fragment(p, f, pass)?,
                    bindings,
                    streams: vec![VertexStream {
                        stride,
                        attributes: attrs,
                        bytes: [0, nv * stride],
                    }],
                    indices: Some([nv * stride, nv * stride + 12 * nt]),
                    vertex_count: nv,
                    skin: None,
                },
                &bin,
            )?;
            let mut paths: [String; 6] = Default::default();
            let mut srgb = [false; 6];
            let rows = p.ptr(pass + 20)?;
            let slots = p.ptr(pass + 24)?;
            for k in 0..p.u16(pass + 10)? as usize {
                let a = rows + 16 * k;
                if p.u16(a + 6)? != 0x202 {
                    continue;
                }
                let unit = p.u16(a)? as usize;
                ensure!(unit < 6, "river texture register");
                let idx = p.u32(a + 12)? as usize;
                ensure!(idx < p.u16(pass + 12)? as usize, "water sampler slot");
                let sampler = slots + 16 * idx;
                let id = p.u32(p.ptr(sampler)?)?;
                srgb[unit] = *p.data.get(sampler + 13).context("river texture control")? & 0x70 == 0x70;
                if !self.images.contains_key(&id) {
                    let desc = p
                        .directory
                        .items
                        .iter()
                        .filter(|it| it.kind == "VRAM_DESC")
                        .find(|it| p.u32(it.payload_offset as usize + 12).ok() == Some(id))
                        .context("missing river texture in owner")?;
                    let desc = crate::texture::VramDesc::read(reader, desc.payload_offset)?;
                    let tex = if unit == water_cube(fp_hash) {
                        desc.cube_atlas(reader, p.directory.texture_base)?
                    } else {
                        desc.decode(reader, p.directory.texture_base)?
                    };
                    self.images.insert(
                        id,
                        upload(&encode_texture(&crysirror_image::encode_png(&tex)?)?)?,
                    );
                }
                paths[unit] = self.images[&id].clone();
            }
            ensure!(
                paths[..if fp_hash==FP_COURT_LOW{5}else{6}].iter().all(|s| !s.is_empty()),
                "missing authored water texture"
            );
            let package = upload(&pkg)?;
            self.draws.push(Installed {
                unit,
                fall:false,
                write_mask: (p.u16(pass+32)?>>12) as u8,
                package,
                tex: paths,
                srgb,
                entity: None,
            });
            added.push(unit);
        }
        Ok(added)
    }
    pub fn has_cascade(&self)->bool{self.draws.iter().any(|r|r.fall)}
    pub fn load_cascade(&mut self,p:&Loaded,reader:&dyn AssetReader,meshes:&mut [crate::mesh::Mesh],upload:impl FnMut(&[u8])->Result<String>)->Result<Vec<String>>{cascade::install(self,p,reader,meshes,upload)}
    pub fn update(
        &mut self,
        time: f32,
        settings:Option<crate::render_settings::RenderSettings>,
        camera: &Value,
        size: [u32; 2],
        next: &mut u32,
        world: &mut Vec<Value>,
    ) -> Result<()> {
        if self.draws.is_empty() {
            return Ok(());
        }
        let cam: crysirror_scene::model::Camera = serde_json::from_value(camera.clone())?;
        let e = glam::Vec3::from_array(cam.eye);
        let view = glam::Mat4::look_at_rh(e, cam.target.into(), cam.up.into());
        let p = cam.projection(size[0] as f32 / size[1] as f32);
        let mut words = (p * view).to_cols_array().map(f32::to_bits).to_vec();
        words.extend(
            [
                e.x, e.y, e.z, time, p.z_axis.z, p.w_axis.z, p.z_axis.w, p.w_axis.w,
            ]
            .map(f32::to_bits),
        );
        for row in &mut self.draws {
            if !row.fall && std::env::var_os("ND_DIAG_OMIT_REFRACTIVE_WATER").is_some(){continue;}
            if row.fall && std::env::var_os("ND_DIAG_OMIT_CASCADE").is_some(){continue;}
            let mut uniforms=words.clone();
            if row.fall {let Some(area)=settings else {continue};uniforms.extend(cascade::uniforms(area,view));}
            let mut textures = row
                .tex
                .iter()
                .enumerate().filter(|(_,path)|!path.is_empty())
                .map(|(i, path)| TextureData {
                    group: 1,
                    binding: 1 + i as u32,
                    image: Some(path.clone()),
                    srgb: row.srgb[i],
                    fallback: [0.; 4],
                    scene: None,
                    bottom_up: false,
                })
                .collect::<Vec<_>>();
            let scene_inputs:&[_]=if row.fall {&[(14,SceneTexture::ReversedDepth)]}else{&[(13,SceneTexture::Color),(14,SceneTexture::ReversedDepth)]};
            for &(binding, scene) in scene_inputs {
                textures.push(TextureData {
                    group: 1,
                    binding,
                    image: None,
                    srgb: false,
                    fallback: [0.; 4],
                    scene: Some(scene),
                    bottom_up: false,
                });
            }
            let blend = BlendComponent {
                src: Factor::SrcAlpha,
                dst: Factor::OneMinusSrcAlpha,
                op: BlendOp::Add,
            };
            let spec = ProgramSpec {
                package: row.package.clone(),
                textures,
                uniforms: [0, 1]
                    .map(|group| UniformData {
                        group,
                        binding: 0,
                        words: uniforms.clone(),
                    })
                    .into(),
                samplers: [(7, Address::Repeat), (8, Address::Clamp)]
                    .map(|(binding, a)| SamplerSpec {
                        group: 1,
                        binding,
                        address: [a; 3],
                        mag: Filter::Linear,
                        min: Filter::Linear,
                        mip: Filter::Linear,
                        compare: None,
                        anisotropy: 1,
                    })
                    .into(),
                state: ProgramState {
                    blend: Some([blend; 2]),
                    write_mask: row.write_mask as _,
                    depth_compare: Compare::LessEqual,
                    depth_write: false,
                    cull: Cull::None,
                    depth_bias: 0,
                    depth_bias_slope: 0.,
                },
                queue: 3000,
                shared: Vec::new(), skin: None,
            };
            if let Some(id) = row.entity {
                world.push(json!({"op":"set_program","id":id,"program":spec}));
            } else {
                *next += 1;
                let id = 0x100 + *next;
                world.push(json!({"op":"spawn","entity":{"id":id,"name":if row.fall {"original waterfall".to_string()} else {format!("original river {}",row.unit)},"geometry":crysirror_scene::model::Geometry::Program(spec)}}));
                row.entity = Some(id);
            }
        }
        Ok(())
    }
}
