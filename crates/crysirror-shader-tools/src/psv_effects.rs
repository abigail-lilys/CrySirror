// SPDX-License-Identifier: MPL-2.0
//! Native GXM variants keep the renderer's binding numbers and record layouts.
use anyhow::{Context, Result};
use crysirror_shaders::wgsl;

pub fn effect(module: &str) -> bool {
    matches!(
        module,
        "lines"
            | "smaa"
            | "dof"
            | "vfx_composite"
            | "vfx_heat_displacement"
            | "vfx_heat_source"
            | "fog_pattern"
            | "vfx_render"
            | "pbr"
            | "sun_shadow_mask"
    )
}

fn span<'a>(s: &'a str, from: &str, to: &str) -> Result<&'a str> {
    let left = s.find(from).with_context(|| format!("missing {from}"))?;
    let end = s[left..]
        .find(to)
        .with_context(|| format!("missing {to}"))?;
    Ok(&s[left..left + end])
}

pub fn source(module: &str, original: &str) -> Result<String> {
    let mut text = match module {
        "pbr" | "sun_shadow_mask" => mesh()?,
        "vfx_composite" => original.replace(span(original,"    let ofs=array","    var near_addr")?, "")
            .replace("ofs[i]", "select(vec2<f32>(select(-step.x,step.x,i==1u),0.),vec2<f32>(0.,select(step.y,-step.y,i==3u)),i>=2u)")
            .replace("var<uniform> edge_fix: vec4<f32>;", "var<uniform> edge_fix: EdgeFix; struct EdgeFix { value:vec4<f32>, }")
            .replace("edge_fix.x", "edge_fix.value.x"),
        "smaa" => original.replace("dot(p-a,along)", "dot(vec2<f32>(p-a),vec2<f32>(along))")
            .replace("dot(b-p,along)", "dot(vec2<f32>(b-p),vec2<f32>(along))"),
        "vfx_render" => {
            // Vita's CPU particles provide world, colour and atlas tile. Keep
            // additive light straight (alpha is consumed by fixed blending).
            let mut s = original.to_owned();
            let extra = span(original, "    if frame.density.z>2.5 {", "    if frame.animation.w>0.5 {")?;
            s=s.replace(extra,"");
            // The driver resolves alive[instance] and binds exactly one
            // Particle at a time. GXM has no vertex storage fetch.
            let geometry = span(original, "    let corners=array", "    let center=")?;
            s.replace("@interpolate(flat) ", "")
                .replace("var<storage, read> particles: array<Particle>;", "var<uniform> particle: Particle;")
                .replace(",@builtin(instance_index) instance:u32", "")
                .replace("particles[alive[instance]]","particle")
                .replace(geometry,"    let corner=vec2<f32>(select(-1.,1.,vertex==1u||vertex==2u||vertex==4u),select(-1.,1.,vertex==2u||vertex>=4u));\n")
                .replace(span(original,"    if frame.density.z>1.5 { o.tangent","    let begin=vec2")?,"")
        }
        _=>original.to_owned(),
    };
    text = super::lower_depth_reads(&text);
    Ok(text)
}

fn mesh() -> Result<String> {
    let p = wgsl::PBR;
    let mut s = wgsl::PBR_COMMON
        .replace("texture_depth_2d_array", "texture_2d<f32>")
        .replace("texture_2d_array<f32>", "texture_2d<f32>")
        .replace(", i32(frame.fog_noise.w), 0.0", ", 0.0")
        .replace(
            "cascades: array<mat4x4<f32>, 4>",
            "cascades: array<vec4<f32>, 16>",
        )
        .replace(
            "var<storage, read> palettes: array<mat4x4<f32>>;",
            "var<uniform> palettes: JointBank; struct JointBank { cols:array<vec4<f32>,128>, }",
        )
        .replace("joints: vec4<u32>", "joints: vec4<f32>");
    // The host binds the current object's palette window at offset zero.
    for lane in ["x", "y", "z", "w"] {
        s = s.replace(
            &format!("palettes[base + s.joints.{lane}]"),
            &format!("joint(u32(s.joints.{lane})*4u)"),
        );
    }
    s.push_str("fn joint(i:u32)->mat4x4<f32>{return mat4x4<f32>(palettes.cols[i],palettes.cols[i+1u],palettes.cols[i+2u],palettes.cols[i+3u]);}\n");
    s.push_str(span(
        wgsl::MATERIAL,
        "struct Material",
        "// D3D single-sample",
    )?);
    s.push_str(span(p, "struct VertexOut", "// Receiver-space")?);
    s.push_str(span(p, "@vertex\nfn vs_main", "// Clustered local lights")?);
    s.push_str(span(p, "fn range_window(", "fn shared_point(")?);
    s.push_str(span(p, "fn point_attenuation(", "fn has_screen_light(")?);
    s.push_str(
        span(
            p,
            "@vertex\nfn vs_screen_light",
            "@fragment\nfn fs_screen_light",
        )?
        .replace(",i32(frame.fog_noise.w),0.", ",0.")
        .as_str(),
    );
    s.push_str(include_str!("psv_mesh.wgsl"));
    s.push_str(wgsl::SUN_SHADOW_MASK);
    Ok(s)
}
